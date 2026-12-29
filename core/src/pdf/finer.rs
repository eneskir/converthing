//! Changes a PDF so that Windows, which draws the pages, draws all of it as finely as the rest.
//!
//! It paints whatever a mask lets through, and the tiles of a pattern, with 96 dots an inch, however many the picture gets. On a
//! larger page the same drawing has more of them. And it looks at what lies below a group that is to be mixed by itself, unless
//! that is a little see-through.

use std::collections::{HashMap, HashSet};
use std::io;
use std::rc::Rc;

use crate::pdf::file::File;
use crate::pdf::object::{Dict, Object};
use crate::pdf::write::{Writer, put_name, put_number, put_object, put_reference};
use crate::pdf::{Leaf, collect_pages, page};

/// So much larger its pages become at most: 384 dots an inch are more than a print needs.
const LARGER: f64 = 4.0;
/// Pages of no larger size are sure to be read, in points.
const LONGEST: f64 = 14_400.0;
/// And no mask may take all memory, in dots.
const FINEST: f64 = 12_000.0;
const DOTS: f64 = 96.0 / 72.0;

/// What is in a file that Windows draws poorly.
#[derive(Default)]
struct Found {
    is_coarse: bool,
    is_mixed: bool,
    /// The drawings that masks are.
    masks: HashSet<u32>,
    /// The groups that are mixed by themselves.
    apart: Vec<u32>,
}

impl Found {
    fn look(&mut self, file: &File, object: &Object) {
        match object {
            Object::Array(items) => items.iter().for_each(|item| self.look(file, item)),
            Object::Dict(dict) => self.look_into(file, dict),
            Object::Stream(stream) => self.look_into(file, &stream.dict),
            _ => {}
        }
    }

    fn look_into(&mut self, file: &File, dict: &Dict) {
        for (key, value) in dict.iter() {
            match key.as_str() {
                "SMask" => {
                    if let Object::Dict(mask) = file.resolve(value) {
                        self.is_coarse = true;
                        if let Some(Object::Reference(form)) = mask.get("G") {
                            self.masks.insert(*form);
                        }
                    }
                }
                "PatternType" => self.is_coarse |= value.number() == Some(1.0),
                "BM" => self.is_mixed |= !matches!(file.resolve(value).name(), Some("Normal" | "Compatible")),
                _ => {}
            }
            self.look(file, value);
        }
    }
}

/// The changed file and how much larger its pages are. Nothing if Windows draws it well as it is.
pub fn finer(file: &File) -> Option<(Vec<u8>, f64)> {
    /// No file has so many objects, but a broken one can say so.
    const MOST: u32 = 8_000_000;
    let numbers = file.numbers_of_objects();
    let mut found = Found::default();
    for &number in &numbers {
        let object = file.resolve(&Object::Reference(number));
        if let Object::Stream(stream) = &object
            && file.entry(&stream.dict, "Subtype").name() == Some("Form")
            && matches!(file.entry(&file.dict(stream.dict.get("Group")), "I"), Object::Bool(true))
        {
            found.apart.push(number);
        }
        found.look(file, &object);
    }
    let apart: HashSet<u32> =
        found.apart.iter().filter(|number| found.is_mixed && !found.masks.contains(number)).copied().collect();
    let pages = if found.is_coarse { collect_pages(file, &mut HashSet::new()) } else { Vec::new() };
    let longest =
        pages.iter().filter_map(|page| sides(file, &page.dict)).flatten().fold(0.0, |most: f64, side| most.max(side.abs()));
    let larger = LARGER.min(LONGEST / longest).min(FINEST / DOTS / longest);
    let pages: HashMap<u32, Leaf> =
        pages.into_iter().filter(|_| larger > 1.2 && larger.is_finite()).filter_map(|page| Some((page.number?, page))).collect();
    let last = numbers.last().copied().filter(|last| *last < MOST)?;
    if pages.is_empty() && apart.is_empty() {
        return None;
    }
    let larger = if pages.is_empty() { 1.0 } else { larger };
    Some((written(file, &numbers, last, &pages, larger, &apart).ok()??, larger))
}

fn sides(file: &File, page: &Dict) -> Option<[f64; 4]> {
    file.numbers(page.get("MediaBox")?).try_into().ok()
}

fn written(
    file: &File,
    numbers: &[u32],
    last: u32,
    pages: &HashMap<u32, Leaf>,
    larger: f64,
    apart: &HashSet<u32>,
) -> io::Result<Option<Vec<u8>>> {
    let Some(Object::Reference(root)) = file.trailer().get("Root") else { return Ok(None) };
    let mut out = Vec::new();
    let mut writer = Writer::hasty(&mut out)?;
    // So every object keeps its number.
    (0..last).for_each(|_| _ = writer.reserve());
    let mut notes = HashSet::new();
    let mut bodies = HashMap::new();
    for (number, page) in pages {
        let Some(body) = larger_page(file, &mut writer, &page.dict, larger)? else { return Ok(None) };
        bodies.insert(*number, body);
        let list = file.entry(&page.dict, "Annots");
        notes.extend(
            list.array()
                .unwrap_or_default()
                .iter()
                .filter_map(|note| if let Object::Reference(number) = note { Some(*number) } else { None }),
        );
    }
    for &number in numbers.iter().filter(|number| **number > 0) {
        let id = number as usize;
        if let Some(body) = bodies.get(&number) {
            writer.fill(id, body)?;
            continue;
        }
        let mut body = Vec::new();
        match file.resolve(&Object::Reference(number)) {
            Object::Null => {}
            Object::Stream(stream) => {
                // The lists of the objects are written anew.
                if matches!(file.entry(&stream.dict, "Type").name(), Some("XRef" | "ObjStm")) {
                    continue;
                }
                let mut dict = (*stream.dict).clone();
                dict.remove("Length");
                if apart.contains(&number) {
                    let place = dict.remove("Matrix");
                    let group = writer.stream(entries(&dict), file.raw(&stream))?;
                    let [state, name] = ["/Aside gs", "/Group Do"];
                    let mut body = entries(&HashMap::from([("BBox".to_owned(), dict.get("BBox").cloned().unwrap_or_default())]));
                    if let Some(place) = place {
                        put_name("Matrix", &mut body);
                        put_object(&place, &mut body);
                    }
                    body.extend(
                        b"/Type/XObject/Subtype/Form/Group<</S/Transparency/I false/K false>>/Resources<</ExtGState<</Aside",
                    );
                    body.extend(b"<</ca .999/CA .999/BM/Normal/SMask/None>>>>/XObject<</Group");
                    put_reference(group, &mut body);
                    body.extend(b">>>>");
                    writer.fill_stream(id, body, format!("{state} {name}").as_bytes())?;
                } else {
                    writer.fill_stream(id, entries(&dict), file.raw(&stream))?;
                }
            }
            Object::Dict(dict) if notes.contains(&number) => {
                put_object(&Object::Dict(Rc::new(larger_note(file, &dict, larger))), &mut body);
                writer.fill(id, &body)?;
            }
            object => {
                put_object(&object, &mut body);
                writer.fill(id, &body)?;
            }
        }
    }
    writer.finish(*root as usize, None)?;
    Ok(Some(out))
}

fn entries(dict: &HashMap<String, Object>) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in dict {
        put_name(key, &mut out);
        put_object(value, &mut out);
    }
    out
}

/// Where something lies on a page, if the entry tells that, on the larger one.
fn larger_place(file: &File, key: &str, value: &Object, larger: f64) -> Object {
    if !matches!(key, "Rect" | "QuadPoints" | "Vertices" | "L" | "MediaBox" | "CropBox" | "BleedBox" | "TrimBox" | "ArtBox") {
        return value.clone();
    }
    match file.resolve(value) {
        Object::Array(_) => Object::Array(file.numbers(value).into_iter().map(|side| Object::Number(side * larger)).collect()),
        other => other,
    }
}

fn larger_note(file: &File, note: &Dict, larger: f64) -> HashMap<String, Object> {
    note.iter().map(|(key, value)| (key.clone(), larger_place(file, key, value, larger))).collect()
}

/// What a page says about itself once its drawing lies on it as a single object: so everything in that grows alike.
fn larger_page<W: io::Write>(file: &File, writer: &mut Writer<W>, page: &Dict, larger: f64) -> io::Result<Option<Vec<u8>>> {
    let (Some(area), Ok(content)) = (page.get("MediaBox"), page::content(file, page)) else { return Ok(None) };
    let form = HashMap::from([
        ("BBox".to_owned(), file.resolve(area)),
        ("Resources".to_owned(), page.get("Resources").cloned().unwrap_or_else(|| Object::Dict(Dict::default()))),
    ]);
    let mut body = entries(&form);
    body.extend(b"/Type/XObject/Subtype/Form");
    let whole = writer.stream(body, &content)?;
    let mut size = Vec::new();
    put_number(larger, &mut size);
    let content = writer.stream("", &[&size[..], b" 0 0 ", &size, b" 0 0 cm /Whole Do"].concat())?;
    let mut out = b"<</Contents".to_vec();
    put_reference(content, &mut out);
    out.extend(b"/Resources<</XObject<</Whole");
    put_reference(whole, &mut out);
    out.extend(b">>>>");
    let rest = page.iter().filter(|(key, _)| !matches!(key.as_str(), "Contents" | "Resources" | "Annots"));
    out.extend(entries(&rest.map(|(key, value)| (key.clone(), larger_place(file, key, value, larger))).collect()));
    if let Object::Array(notes) = file.entry(page, "Annots") {
        let larger = |note: &Object| match note {
            Object::Dict(note) => Object::Dict(Rc::new(larger_note(file, note, larger))),
            note => note.clone(),
        };
        put_name("Annots", &mut out);
        put_object(&Object::Array(notes.iter().map(larger).collect()), &mut out);
    }
    out.extend(b">>");
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(objects: &[&str]) -> File {
        let mut out = Vec::new();
        let mut writer = Writer::new(&mut out).unwrap();
        for object in objects {
            match object.split_once(" stream ") {
                Some((entries, data)) => writer.stream(entries, data.as_bytes()).unwrap(),
                None => writer.object(object).unwrap(),
            };
        }
        writer.finish(1, None).unwrap();
        File::open(out).unwrap()
    }

    const PAGES: &str =
        "<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 200 100]/Resources<</ExtGState<</M 5 0 R>>/XObject<</G 6 0 R>>>>>>";

    #[test]
    fn a_page_with_a_mask_grows_and_what_lies_on_it_too() {
        let old = file(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            PAGES,
            "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Annots[7 0 R]/Rotate 90>>",
            " stream /M gs /G Do",
            "<</SMask<</S/Luminosity/G 6 0 R>>/BM/Multiply>>",
            "/Subtype/Form/BBox[0 0 9 9]/Matrix[1 0 0 1 5 5]/Group<</S/Transparency/I true>> stream 0 g",
            "<</Subtype/Link/Rect[1 2 3 4]>>",
        ]);
        let (new, larger) = finer(&old).unwrap();
        assert_eq!(larger, 4.0);
        let new = File::open(new).unwrap();
        let pages = collect_pages(&new, &mut HashSet::new());
        let page = &pages[0].dict;
        assert_eq!(sides(&new, page), Some([0.0, 0.0, 800.0, 400.0]));
        assert_eq!(new.entry(page, "Rotate").number(), Some(90.0));
        assert_eq!(page::content(&new, page).unwrap().trim_ascii(), b"4 0 0 4 0 0 cm /Whole Do");
        let note = new.dict(new.entry(page, "Annots").array().unwrap().first());
        assert_eq!(new.numbers(&note["Rect"]), [4.0, 8.0, 12.0, 16.0]);
        // The group is a mask here, and one of those has to stay as it is.
        assert!(
            matches!(new.resolve(&Object::Reference(6)), Object::Stream(form) if form.dict.contains_key("Matrix") && new.unpack_stream(&form).unwrap() == b"0 g")
        );
    }

    #[test]
    fn a_group_that_is_mixed_by_itself_gets_a_layer() {
        let old = file(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            PAGES,
            "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
            " stream /M gs /G Do",
            "<</BM/Multiply>>",
            "/Subtype/Form/BBox[0 0 9 9]/Matrix[1 0 0 1 5 5]/Group<</S/Transparency/I true>> stream 0 g",
        ]);
        let (new, larger) = finer(&old).unwrap();
        assert_eq!(larger, 1.0);
        let new = File::open(new).unwrap();
        let Object::Stream(form) = new.resolve(&Object::Reference(6)) else { panic!("no form") };
        assert_eq!(new.unpack_stream(&form).unwrap(), b"/Aside gs /Group Do");
        let inner = new.dict(form.dict.get("Resources").map(|own| new.entry(&new.dict(Some(own)), "XObject")).as_ref());
        let Object::Stream(inner) = new.resolve(&inner["Group"]) else { panic!("no group") };
        assert!(
            new.unpack_stream(&inner).unwrap() == b"0 g"
                && !inner.dict.contains_key("Matrix")
                && form.dict.contains_key("Matrix")
        );
    }

    #[test]
    fn a_plain_file_stays_as_it_is() {
        let pages = "<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 200 100]>>";
        assert!(
            finer(&file(&["<</Type/Catalog/Pages 2 0 R>>", pages, "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>", " stream 0 g"]))
                .is_none()
        );
    }
}
