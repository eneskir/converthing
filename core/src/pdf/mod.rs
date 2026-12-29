//! Reads PDF files, and the PDF inside Illustrator files, into a drawing; and writes PDF files.

mod book;
pub(crate) mod cipher;
mod clip;
mod color;
mod copy;
pub mod digest;
mod embed;
pub(crate) mod fax;
pub(crate) mod file;
pub(crate) mod filter;
mod finer;
pub(crate) mod font;
mod function;
mod image;
mod inks;
mod jbig2;
mod jbig2_write;
pub(crate) mod jpeg;
pub(crate) mod jpx;
mod labels;
mod lay;
mod limits;
mod mask;
mod mesh;
pub(crate) mod object;
pub mod order;
pub(crate) mod outline;
mod page;
mod photo;
mod plain;
mod private;
mod reading;
mod shading;
mod sheet;
pub(crate) mod standard;
mod tags;
mod thin;
mod unseen;
pub(crate) mod write;

use std::collections::{HashMap, HashSet};

pub use book::{About, Book, Source, Wanted};
pub use copy::form_of_page;
pub use embed::Embedded;
pub use jbig2_write::pack as black_and_white;
pub use lay::{color_words, exact, lay, line_words, number, numbers, put_path, shading};
pub use outline::{Cff, TrueType, moved};
pub use page::{GROUP, LOCK};
pub use photo::photo;
pub use plain::plain;
pub use private::{data as private_data, is_kept_back};
pub use sheet::{ABOVE, Area, BELOW, Sheet, Shown, Taken, Word, about, is_from_right, taken};
pub use tags::{Kid, Part, parts};
pub use thin::thin;
pub use unseen::Unseen;
pub use write::{Id, Writer, deflated, hash, put_name, put_string};

use crate::document::{Loss, times};
use crate::error::{Error, Result, damaged};
use crate::layout::Piece;
use crate::matrix::{Bounds, Matrix};
use crate::pdf::cipher::Cipher;
use crate::pdf::file::File;
use crate::pdf::limits::Limits;
use crate::pdf::object::{Dict, Object};
use crate::pdf::page::{Losses, Painter};
use crate::pdf::sheet::Place;
use crate::vector::{Drawing, Item, Page, Point, layer_path};

/// A file whose pages Windows draws as they are meant, and how much larger they are there. Nothing if it does so already.
pub fn for_windows(data: Vec<u8>) -> Option<(Vec<u8>, f64)> {
    let file = File::open(data).ok()?;
    let (file, is_told) = match inks::with_told_inks(&file) {
        Some(told) => (File::open(told).ok()?, true),
        None => (file, false),
    };
    finer::finer(&file).or_else(|| is_told.then(|| (file.into_data(), 1.0)))
}

/// What the user may decide about a drawing.
#[derive(Clone, Copy, Default)]
pub struct Choices {
    /// Text looks right without its fonts then, and cannot be edited as text any more.
    pub text_as_curves: bool,
    /// What CorelDRAW does not have but every other kind does stays: groups that mix as one, opacity masks, dashes of any length.
    pub is_free: bool,
}

/// Reads the drawing and what of it could not be carried over.
pub fn read(data: Vec<u8>, title: &str, choices: Choices) -> Result<(Drawing, Vec<Loss>)> {
    let file = File::open(data)?;
    file.check_copying()?;
    let catalog = file.catalog();
    let found = collect_pages(&file, &mut HashSet::new());
    if found.is_empty() {
        return damaged("the PDF has no pages");
    }
    let states = LayerStates { hidden: hidden_layers(&file, &catalog), locked: locked_layers(&file, &catalog) };
    let many = found.len() > 1;
    let mut pages = Vec::new();
    let mut losses = Vec::new();
    let limits = Limits::new();
    for (index, page) in found.iter().enumerate() {
        let (page, lost) = paint(&file, &page.dict, &states, &limits, choices)?;
        losses.extend(
            lost.into_iter()
                .map(|((layer, what), count)| Loss { layer: layer_path(many, index, &layer), what: times(&what, count) }),
        );
        pages.push(page);
    }
    if pages.first().is_some_and(only_excuses) {
        return Err(Error::NoDrawing);
    }
    if file.restricted().is_some() {
        losses.push(Loss { layer: String::new(), what: "its protection against changes left out".to_owned() });
    }
    if limits.is_coarse() {
        let what = "pictures made of other objects are coarser than usual: there are very many".to_owned();
        losses.push(Loss { layer: String::new(), what });
    }
    Ok((Drawing { title: title.to_owned(), pages }, losses))
}

/// How the owner of a file that everybody can read keeps others from changing it, if they do.
pub fn protection(data: Vec<u8>) -> Option<Cipher> {
    file::find(&data, b"/Encrypt")?;
    File::open(data).ok()?.restricted().cloned()
}

pub fn is_locked(data: Vec<u8>) -> bool {
    matches!(File::open(data), Err(Error::Locked))
}

/// What the file says of its layers, by object number.
#[derive(Default)]
struct LayerStates {
    hidden: HashSet<u32>,
    locked: HashSet<u32>,
}

fn paint(file: &File, page: &Dict, states: &LayerStates, limits: &Limits, choices: Choices) -> Result<(Page, Losses)> {
    let Frame { width, height, matrix, shown } = page_frame(file, page);
    let mut painter = Painter::new(file, &states.hidden, limits, matrix, shown);
    painter.locked.clone_from(&states.locked);
    painter.text_as_curves = choices.text_as_curves;
    painter.is_free = choices.is_free;
    let content = page::content(file, page)?;
    painter.run(&content, &file.dict(page.get("Resources")));
    painter.annotations(page);
    let painted = painter.finish();
    Ok((Page { width, height, layers: painted.layers }, painted.losses))
}

/// How many dots an inch each picture on the page has where it is drawn largest, by its place in the file, and the longer
/// side of the page. An error when that cannot be told of all of them.
fn dots_of_pictures(file: &File, page: &Dict) -> Result<(HashMap<usize, f64>, f64)> {
    let Frame { width, height, matrix, shown } = page_frame(file, page);
    let (hidden, limits) = (HashSet::new(), Limits::new());
    let mut painter = Painter::new(file, &hidden, &limits, matrix, shown);
    painter.dots = Some(HashMap::new());
    painter.run(&page::content(file, page)?, &file.dict(page.get("Resources")));
    painter.annotations(page);
    Ok((painter.dots.unwrap_or_default(), width.max(height)))
}

/// The text that a page has of its own.
#[derive(Default)]
pub struct Written {
    /// Text that runs another way is apart, that with most letters first.
    pub ways: Vec<Vec<Piece>>,
    pub seen: usize,
    pub unseen: usize,
    /// Letters that the file does not name.
    pub unknown: usize,
    /// How much of the page lies under pictures; more than 1 when they cover each other.
    pub pictures: f64,
}

/// The text of one page, with its places from the upper left corner.
pub fn written(source: &Source, page: usize) -> Result<Written> {
    let (file, page) = (&source.file, &source.pages.get(page).ok_or(Error::Lacks("page of that number"))?.dict);
    let Frame { width, height, matrix, shown } = page_frame(file, page);
    file.check_copying()?;
    let (hidden, limits) = (hidden_layers(file, &file.catalog()), Limits::new());
    let mut painter = Painter::new(file, &hidden, &limits, matrix, shown);
    painter.reading = Some(page::Reading::default());
    painter.run(&page::content(file, page)?, &file.dict(page.get("Resources")));
    painter.annotations(page);
    let reading = painter.reading.unwrap_or_default();

    let mut written = Written { pictures: reading.pictures / (width * height), ..Written::default() };
    let mut ways: HashMap<i32, Vec<Piece>> = HashMap::new();
    for word in reading.words {
        let Some(Place { degrees, left, right, base, size }) = Place::of(&word, width, height) else { continue };
        let letters = word.text.chars().filter(|letter| !letter.is_whitespace()).count();
        *if word.is_seen { &mut written.seen } else { &mut written.unseen } += letters;
        written.unknown += word.unknown;
        let piece = Piece { text: word.text, left, top: base - ABOVE * size, right, bottom: base + BELOW * size, of: Vec::new() };
        ways.entry(degrees.rem_euclid(360)).or_default().push(piece);
    }
    let count = |pieces: &[Piece]| pieces.iter().map(|piece| piece.text.len()).sum::<usize>();
    let mut ways: Vec<_> = ways.into_iter().collect();
    ways.sort_by_key(|(degrees, pieces)| (std::cmp::Reverse(count(pieces)), *degrees));
    written.ways = ways.into_iter().map(|(_, pieces)| pieces).collect();
    Ok(written)
}

/// What a page is drawn with.
#[cfg(test)]
pub(crate) fn words_of(file: Vec<u8>, page: usize) -> String {
    let source = Source::open(file).unwrap();
    String::from_utf8(page::content(&source.file, &source.pages[page].dict).unwrap()).unwrap()
}

/// Leads from a page as it is drawn, 1 wide and 1 high from its upper left corner, to the units of its content.
pub fn drawn_to_page(source: &Source, page: usize) -> Result<Matrix> {
    let (file, page) = (&source.file, &source.pages.get(page).ok_or(Error::Lacks("page of that number"))?.dict);
    let sides = |key: &str| {
        let sides: [f64; 4] = page.get(key).map(|sides| file.numbers(sides))?.try_into().ok()?;
        Bounds::around([(sides[0], sides[1]), (sides[2], sides[3])].map(|(x, y)| Point { x, y }))
    };
    let whole = sides("MediaBox").unwrap_or(Bounds { left: 0.0, bottom: 0.0, right: 612.0, top: 792.0 });
    let Bounds { left, bottom, right, top } = sides("CropBox").map_or(whole, |shown| shown.common(whole));
    let (width, height) = (right - left, top - bottom);
    let quarter_turns = (file.entry(page, "Rotate").number().unwrap_or(0.0) / 90.0) as i64;
    Ok(match quarter_turns.rem_euclid(4) {
        1 => Matrix([0.0, height, width, 0.0, left, bottom]),
        2 => Matrix([-width, 0.0, 0.0, height, right, bottom]),
        3 => Matrix([0.0, -height, -width, 0.0, right, top]),
        _ => Matrix([width, 0.0, 0.0, -height, left, top]),
    })
}

/// Whether the page is the one Illustrator writes when somebody saves a drawing without its PDF.
fn only_excuses(page: &Page) -> bool {
    fn gather(items: &[Item], text: &mut String) {
        for item in items {
            match item {
                Item::Text(line) => text.extend(line.text.split_whitespace()),
                Item::Group(items) => gather(items, text),
                Item::Clip(clip) => gather(&clip.items, text),
                Item::Shape(_) | Item::Picture(_) => {}
            }
        }
    }
    let mut text = String::new();
    page.layers.iter().for_each(|layer| gather(&layer.items, &mut text));
    text.starts_with("ThisisanAdobe") && text.contains("savedwithoutPDFContent")
}

/// A page, and what it is known by in the file.
struct Leaf {
    number: Option<u32>,
    dict: Dict,
}

/// The pages in order, each with what it takes from the tree above it. `seen` gets the numbers of everything in the tree.
fn collect_pages(file: &File, seen: &mut HashSet<u32>) -> Vec<Leaf> {
    let root = file.catalog().get("Pages").cloned().unwrap_or_default();
    let (mut pages, mut waiting) = (Vec::new(), vec![(root, Dict::default(), true)]);
    while let Some((node, above, is_root)) = waiting.pop() {
        let number = if let Object::Reference(number) = node { Some(number) } else { None };
        let is_new = number.map_or(is_root, |number| seen.insert(number));
        let mut dict = (*file.dict(Some(&node))).clone();
        for key in ["Resources", "MediaBox", "CropBox", "Rotate"] {
            if let (false, Some(value)) = (dict.contains_key(key), above.get(key)) {
                dict.insert(key.to_owned(), value.clone());
            }
        }
        let dict = Dict::new(dict);
        match file.entry(&dict, "Kids").array() {
            None => pages.push(Leaf { number, dict }),
            Some(kids) if is_new => {
                let kids = kids.iter().rev().filter(|kid| matches!(kid, Object::Reference(_) | Object::Dict(_)));
                waiting.extend(kids.map(|kid| (kid.clone(), dict.clone(), false)));
            }
            // It runs in circles.
            Some(_) => {}
        }
    }
    pages
}

struct Frame {
    /// Of the finished page, in points.
    width: f64,
    height: f64,
    /// From the content to a page that starts at zero.
    matrix: Matrix,
    /// The page with what bleed the file has around it.
    shown: Bounds,
}

fn page_frame(file: &File, page: &Dict) -> Frame {
    const MOST_BLEED: f64 = 72.0;
    const A4: [f64; 4] = [0.0, 0.0, 595.276, 841.89];
    let sides = |key: &str| {
        let sides: [f64; 4] = file.numbers(page.get(key)?).try_into().ok()?;
        let [x0, y0, x1, y1] = sides;
        let sides = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
        (sides[2] - sides[0] > 0.0 && sides[3] - sides[1] > 0.0).then_some(sides)
    };
    // The trimmed page is what the client gets; bleed around it stays outside the page, as in CorelDRAW.
    let [left, bottom, right, top] = ["TrimBox", "CropBox", "MediaBox"].into_iter().find_map(sides).unwrap_or(A4);
    let unit = file.entry(page, "UserUnit").number().filter(|unit| *unit > 0.0).unwrap_or(1.0);
    let (width, height) = ((right - left) * unit, (top - bottom) * unit);
    let quarter_turns = (file.entry(page, "Rotate").number().unwrap_or(0.0) / 90.0) as i64;
    let start = Matrix([unit, 0.0, 0.0, unit, -left * unit, -bottom * unit]);
    let (width, height, matrix) = match quarter_turns.rem_euclid(4) {
        1 => (height, width, start.then(Matrix([0.0, -1.0, 1.0, 0.0, 0.0, width]))),
        2 => (width, height, start.then(Matrix([-1.0, 0.0, 0.0, -1.0, width, height]))),
        3 => (height, width, start.then(Matrix([0.0, 1.0, -1.0, 0.0, height, 0.0]))),
        _ => (width, height, start),
    };
    let trimmed = Bounds { left: 0.0, bottom: 0.0, right: width, top: height };
    let [left, bottom, right, top] = sides("MediaBox").unwrap_or([left, bottom, right, top]);
    let paper = Bounds::around([(left, bottom), (right, top)].map(|(x, y)| matrix.apply(x, y)));
    let shown = paper.map_or(trimmed, |paper| paper.common(trimmed.grown(MOST_BLEED)).with(trimmed));
    Frame { width, height, matrix, shown }
}

/// The numbers of the objects that a list names.
fn numbers_in(file: &File, dict: &Dict, key: &str) -> Vec<u32> {
    let list = file.entry(dict, key);
    let number = |object: &Object| if let Object::Reference(number) = object { Some(*number) } else { None };
    list.array().unwrap_or_default().iter().filter_map(number).collect()
}

/// The layers that nobody is to change.
fn locked_layers(file: &File, catalog: &Dict) -> HashSet<u32> {
    let shown = file.dict(file.dict(catalog.get("OCProperties")).get("D"));
    numbers_in(file, &shown, "Locked").into_iter().collect()
}

fn hidden_layers(file: &File, catalog: &Dict) -> HashSet<u32> {
    let layers = file.dict(catalog.get("OCProperties"));
    let shown = file.dict(layers.get("D"));
    let numbers = |dict: &Dict, key: &str| numbers_in(file, dict, key);
    let mut hidden = HashSet::new();
    if file.entry(&shown, "BaseState").name() == Some("OFF") {
        hidden.extend(numbers(&layers, "OCGs"));
        for number in numbers(&shown, "ON") {
            hidden.remove(&number);
        }
    }
    hidden.extend(numbers(&shown, "OFF"));
    hidden
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::error::Error;
    use crate::vector::Fill;
    use crate::vector::{Blend, Color, GradientKind, Item, Layer, Mix, Paint, Pixels, Shape};

    /// A file of one 200 by 100 page. It has no index, so reading it also tests the search for objects.
    fn pdf(page: &str, resources: &str, content: &str, objects: &str) -> Vec<u8> {
        format!(
            "%PDF-1.6\n1 0 obj <</Type/Catalog/Pages 2 0 R /OCProperties <</OCGs [8 0 R 9 0 R] /D <</OFF [9 0 R]>> >> >> endobj\n\
             2 0 obj <</Type/Pages/Kids [3 0 R]/Count 1/MediaBox [0 0 200 100]>> endobj\n\
             3 0 obj <</Type/Page/Parent 2 0 R {page} /Contents 4 0 R /Resources <<{resources}\n\
             /Properties <</A 8 0 R /B 9 0 R>> >> >> endobj\n\
             4 0 obj <</Length {}>> stream\n{content}\nendstream endobj\n\
             8 0 obj <</Type/OCG/Name (Art)>> endobj 9 0 obj <</Type/OCG/Name <FEFF011E>>> endobj\n{objects}\n",
            content.len(),
        )
        .into_bytes()
    }

    fn page(content: &str) -> (Page, Vec<String>) {
        page_with("", "", content, "")
    }

    fn page_with(page: &str, resources: &str, content: &str, objects: &str) -> (Page, Vec<String>) {
        let (mut drawing, losses) =
            read(pdf(page, resources, content, objects), "test", Choices::default()).expect("a readable file");
        assert_eq!(drawing.pages.len(), 1);
        (drawing.pages.remove(0), losses.into_iter().map(|loss| loss.what).collect())
    }

    fn items(page: &Page) -> &[Item] {
        let [Layer { items, .. }] = &page.layers[..] else { panic!("{} layers", page.layers.len()) };
        items
    }

    fn color_of(shape: &Shape) -> Color {
        let Some(Paint::Color(color)) = shape.fill.as_ref().map(|fill| &fill.paint) else { panic!("no plain colour") };
        *color
    }

    fn texts(page: &Page) -> Vec<&str> {
        let texts =
            items(page).iter().map(|item| if let Item::Text(line) = item { &line.text[..] } else { panic!("not a text") });
        texts.collect()
    }

    #[test]
    fn a_path_filled_and_then_outlined_is_one_object() {
        let (page, losses) = page("0 1 1 0 k 10 10 50 20 re f 1 0 0 RG 2 w 10 10 50 20 re S 0 0 5 5 re S");
        let [Item::Shape(first), Item::Shape(second)] = items(&page) else { panic!("not two shapes") };
        assert_eq!(color_of(first), Color::Cmyk([0.0, 1.0, 1.0, 0.0]));
        assert_eq!(first.stroke.as_ref().unwrap().color, Color::Rgb([1.0, 0.0, 0.0]));
        assert!(second.fill.is_none());
        assert!(losses.is_empty());
    }

    #[test]
    fn layers_keep_their_names_and_whether_they_show() {
        let square = "0 0 9 9 re f";
        let content = format!("/OC /A BDC {square} /OC /A BDC {square} {square} EMC EMC /OC /B BDC {square} EMC {square}");
        let (page, _) = page(&content);
        let layers: Vec<_> = page.layers.iter().map(|layer| (layer.name.as_str(), layer.visible, layer.items.len())).collect();
        assert_eq!(layers, [("Art", true, 2), ("\u{11e}", false, 1), ("Layer 1", true, 1)]);
        let Item::Group(inside) = &page.layers[0].items[1] else { panic!("no group") };
        assert_eq!((inside.name.as_deref(), inside.len()), (Some("Art"), 2));
    }

    #[test]
    fn a_layer_hidden_inside_another_becomes_one_of_its_own() {
        let square = "0 0 9 9 re f";
        let (page, losses) = page(&format!("/OC /A BDC {square} /OC /B BDC {square} EMC {square} EMC {square}"));
        let layers: Vec<_> = page.layers.iter().map(|layer| (layer.name.as_str(), layer.visible, layer.items.len())).collect();
        assert_eq!(layers, [("Art", true, 2), ("Art/\u{11e}", false, 1), ("Layer 1", true, 1)]);
        assert_eq!(losses, ["hidden layer in a group written as a layer of its own"]);
    }

    #[test]
    fn a_lock_stays_and_an_ink_names_what_it_paints() {
        let spaces = "/ColorSpace <</S [/Separation/CutContour/DeviceCMYK \
                      <</FunctionType 2/Domain [0 1]/C0 [0 0 0 0]/C1 [0 1 0 0]/N 1>>]>>";
        let file = pdf("", spaces, "/OC /A BDC /S CS 1 SCN 0 0 9 9 re S EMC", "");
        let file = String::from_utf8(file).unwrap().replace("/OFF [9 0 R]", "/OFF [9 0 R] /Locked [8 0 R]");
        let (drawing, losses) = read(file.into_bytes(), "test", Choices::default()).unwrap();
        let [Item::Shape(line)] = items(&drawing.pages[0]) else { panic!("not one line") };
        assert_eq!(line.name.as_deref(), Some("CutContour"));
        assert!(drawing.pages[0].layers[0].locked);
        assert!(losses.iter().all(|loss| !loss.what.contains("lock")));
    }

    #[test]
    fn an_object_is_printed_over_what_lies_below_when_that_keeps_the_same_inks() {
        let states =
            "/ExtGState <</All <</OP true/OPM 1>>/Fills <</OP false/op true/OPM 1>>/Plain <</op true/OPM 0>>/Off <</OP false>>>>";
        let paths = "0 0 0 1 K 0 0 0 1 k /All gs 0 0 9 9 re B /Fills gs 0 0 8 8 re B /Plain gs 0 0 7 7 re f 0 0 1 rg 0 0 6 6 re f /Off gs 0 0 0 1 k 0 0 5 5 re f";
        let (drawing, losses) = read(pdf("", states, paths, ""), "test", Choices::default()).unwrap();
        let over: Vec<_> = items(&drawing.pages[0])
            .iter()
            .map(|item| {
                let Item::Shape(shape) = item else { panic!("not a shape") };
                (shape.fill.as_ref().map(|fill| fill.overprint), shape.stroke.as_ref().map(|stroke| stroke.overprint))
            })
            .collect();
        let plain = (Some(false), None);
        assert_eq!(over, [(Some(true), Some(true)), (Some(true), Some(false)), plain, plain, plain]);
        let losses: Vec<_> = losses.iter().map(|loss| loss.what.as_str()).collect();
        assert_eq!(losses, ["overprint left out (2 times)"]);
    }

    #[test]
    fn a_layer_can_be_left_out_and_its_losses_go_with_it() {
        let square = "0 0 9 9 re f";
        let content = format!("/OC /A BDC {square} EMC /OC /B BDC {square} EMC");
        let open = || read(pdf("", "", &content, ""), "test", Choices::default()).unwrap().0;
        let loss = |layer: &str, what: &str| Loss { layer: layer.into(), what: what.into() };
        let other = "\u{11e}";
        let mut drawing = open();
        assert_eq!(drawing.count_names(), 2);
        let mut losses = vec![loss("Art", "overprint left out"), loss(other, "overprint left out"), loss("", "comment left out")];
        drawing.leave_out(&["Art".into()], &mut losses).unwrap();
        assert_eq!(drawing.pages[0].layers.iter().map(|layer| &layer.name[..]).collect::<Vec<_>>(), [other]);
        assert_eq!(losses, [loss(other, "overprint left out"), loss("", "comment left out"), loss("Art", "left out as asked")]);
        assert!(matches!(open().leave_out(&["Other".into()], &mut Vec::new()), Err(Error::NoLayer(_))));
        assert!(matches!(open().leave_out(&["Art".into(), other.into()], &mut Vec::new()), Err(Error::NothingLeft)));
    }

    #[test]
    fn pieces_of_text_on_one_line_are_joined() {
        let font = "/Font <</F <</Type/Font/Subtype/TrueType/BaseFont/ABCDEF+Arial-BoldMT/FirstChar 65/Widths [500 500 500]\
                    /Encoding <</BaseEncoding/WinAnsiEncoding/Differences [66/Idotaccent]>> >> >>";
        let content = "BT /F 10 Tf 20 50 Td [(A) -20 (B)] TJ (C) Tj 9 0 Td (A) Tj 0 -12 Td (A) Tj 90 0 Td (C) Tj ET";
        let (page, losses) = page_with("", font, content, "");
        assert_eq!(texts(&page), ["A\u{130}C", "A", "A", "C"]);
        let Item::Text(first) = &items(&page)[0] else { unreachable!() };
        assert_eq!((first.face.family.as_str(), first.face.weight), ("Arial", 700));
        assert!((first.width - 15.2).abs() < 1e-9);
        assert!(losses.is_empty(), "{losses:?}");
    }

    #[test]
    fn room_between_letters_is_kept_and_kerning_is_left_to_the_font() {
        let font = "/Font <</F <</Type/Font/Subtype/TrueType/BaseFont/Arial/FirstChar 32/Widths [250]/Encoding/WinAnsiEncoding\
                    /FontDescriptor <</MissingWidth 500>> >> >>";
        let spacing = |content: &str| {
            let (page, losses) = page_with("", font, &format!("BT /F 10 Tf 20 50 Td {content} ET"), "");
            let [Item::Text(line)] = items(&page) else { panic!("not one text") };
            let rounded = |part: f64| (part * 1000.0).round() / 1000.0;
            (rounded(line.spacing.letters), rounded(line.spacing.words), losses.len())
        };
        assert_eq!(spacing("(AB CD) Tj"), (0.0, 1.0, 0));
        // CorelDRAW adds no room beside a space (measured on its web version), so the space takes that of both sides.
        assert_eq!(spacing("0.5 Tc -0.5 Tw (AB CD) Tj"), (0.2, 1.2, 0));
        // Of two spaces only one is widened. Spaces at the end count for nothing.
        assert_eq!(spacing("0.5 Tc (AB  CD ) Tj"), (0.2, 1.6, 0));
        assert_eq!(spacing("[(AB) 80 (CDE)] TJ"), (0.0, 1.0, 0));
        assert_eq!(spacing("[(A) -50 (B) -50 (C) -90 (D) -50 (E)] TJ"), (0.2, 1.0, 0));
        // Moves beside a space are room at the space; a wide one is a tab, and starts a text of its own.
        assert_eq!(spacing("[(AB ) -100 (CD ) -50 (E)] TJ"), (0.0, 1.3, 0));
        assert_eq!(spacing("[(AB) -300 (CDEFG)] TJ"), (0.0, 1.2, 0));
        // Moves after every letter: those beside the space count once.
        assert_eq!(spacing("[(A) -20 (B) -20 ( ) -20 (C) -20 (D)] TJ"), (0.08, 1.16, 0));
        assert_eq!(spacing("0.5 Tc (AB) Tj ( CD) Tj"), (0.2, 1.4, 0));
        // Two values in one line: their mean, and the report says so.
        assert_eq!(spacing("(AB) Tj 1 Tc (CD) Tj"), (0.2, 1.0, 1));
    }

    #[test]
    fn clipping_stays_only_where_it_hides_something() {
        let (page, losses) = page(
            "q 0 0 100 100 re W n 10 10 20 20 re f 90 40 20 20 re f 150 10 20 20 re f \
             0 0 m 50 0 l 0 50 l h W n 5 5 10 10 re f 20 20 20 20 re S 0 0 9 60 re S Q 150 10 20 20 re f",
        );
        let [Item::Shape(_), Item::Shape(cut), Item::Shape(_), Item::Clip(clip), Item::Shape(_)] = items(&page) else {
            panic!("other items: {}", items(&page).len());
        };
        // A box cut by a box is a smaller box.
        let bounds = crate::matrix::Bounds::of_path(&cut.path).unwrap();
        assert_eq!((bounds.left, bounds.bottom, bounds.right, bounds.top), (90.0, 40.0, 100.0, 60.0));
        assert_eq!((clip.path.len(), clip.items.len()), (4, 2));
        assert!(losses.is_empty());
    }

    #[test]
    fn a_gradient_keeps_the_bends_of_its_function() {
        let function = "<</FunctionType 3/Domain [0 1]/Bounds [.25]/Encode [0 1 0 1]/Functions [\
                        <</FunctionType 2/Domain [0 1]/C0 [1 0 0]/C1 [0 1 0]/N 1>> <</FunctionType 2/Domain [0 1]/C0 [0 1 0]/C1 [0 0 1]/N 1>>]>>";
        let shading = format!(
            "/Shading <</S <</ShadingType 2/ColorSpace/DeviceRGB/Coords [0 0 80 0]/Extend [true true]/Function {function}>>>>"
        );
        let (page, losses) = page_with("", &shading, "q 10 10 80 80 re W n 1 0 0 1 10 0 cm /S sh Q", "");
        let [Item::Shape(shape)] = items(&page) else { panic!("not one shape") };
        let Some(Paint::Gradient(gradient)) = shape.fill.as_ref().map(|fill| &fill.paint) else { panic!("no gradient") };
        assert_eq!((gradient.start.x, gradient.end.x), (10.0, 90.0));
        assert_eq!(gradient.stops.iter().map(|stop| stop.at).collect::<Vec<_>>(), [0.0, 0.25, 1.0]);
        assert_eq!(gradient.stops[1].color, Color::Rgb([0.0, 1.0, 0.0]));
        assert!(losses.is_empty(), "{losses:?}");
    }

    #[test]
    fn pictures_in_the_content_and_in_the_file() {
        let picture = "10 0 obj <</Type/XObject/Subtype/Image/Width 2/Height 1/BitsPerComponent 8/ColorSpace/DeviceGray/SMask 11 0 R\
                       /Length 2>> stream\nA\u{7f}\nendstream endobj\n\
                       11 0 obj <</Type/XObject/Subtype/Image/Width 1/Height 2/BitsPerComponent 1/ColorSpace/DeviceGray/Length 2>> stream\n@A\nendstream endobj";
        let content = "q 40 0 0 20 0 0 cm /X Do /X Do Q q 9 0 0 9 50 50 cm 0 1 1 0 k BI /W 2 /H 1 /IM true ID @ EI Q";
        let (page, losses) = page_with("", "/XObject <</X 10 0 R>>", content, picture);
        let [Item::Picture(first), Item::Picture(again), Item::Picture(stencil)] = items(&page) else {
            panic!("other items: {}", items(&page).len());
        };
        assert!(Rc::ptr_eq(&first.image, &again.image));
        assert_eq!(first.matrix, [40.0, 0.0, 0.0, 20.0, 0.0, 0.0]);
        // Grey is black ink; the mask has more rows than the picture, so the picture grows to its size.
        assert_eq!((first.image.width, first.image.height), (2, 2));
        let Pixels::Cmyk(pixels) = &first.image.pixels else { panic!("not in ink") };
        assert_eq!(pixels[..8], [0, 0, 0, 255 - b'A', 0, 0, 0, 255 - 0x7f]);
        assert_eq!(first.image.alpha.as_deref(), Some(&[0; 4][..]));
        assert_eq!(stencil.image.alpha.as_deref(), Some(&[255, 0][..]));
        assert!(losses.is_empty(), "{losses:?}");
    }

    #[test]
    fn a_turned_page_with_bleed_and_large_units() {
        let (page, _) = page_with("/Rotate 90 /UserUnit 10 /TrimBox [10 10 110 60]", "", "10 10 100 50 re f", "");
        assert_eq!((page.width, page.height), (500.0, 1000.0));
        let Item::Shape(shape) = &items(&page)[0] else { panic!("not a shape") };
        let bounds = crate::matrix::Bounds::of_path(&shape.path).unwrap();
        assert_eq!((bounds.left, bounds.bottom, bounds.right, bounds.top), (0.0, 0.0, 500.0, 1000.0));
    }

    #[test]
    fn a_spot_colour_is_mixed_and_reported() {
        let spaces = "/ColorSpace <</S [/Separation/Gold#20Foil/DeviceCMYK <</FunctionType 2/Domain [0 1]/C0 [0 0 0 0]/C1 [0 .2 .8 .1]/N 1>>]>>";
        let (page, losses) = page_with("", spaces, "/S cs 0.5 scn 0 0 9 9 re f", "");
        let Item::Shape(shape) = &items(&page)[0] else { panic!("not a shape") };
        assert_eq!(color_of(shape), Color::Cmyk([0.0, 0.1, 0.4, 0.05]));
        assert_eq!(losses, ["spot colour Gold Foil written as a mix of other colours"]);
    }

    #[test]
    fn a_form_or_pattern_that_holds_itself_ends() {
        let resources = "/XObject <</X 10 0 R>> /Pattern <</P 11 0 R>>";
        let objects = "10 0 obj <</Subtype/Form/BBox [0 0 50 50]/Resources <</XObject <</X 10 0 R>> >>/Length 12>> stream\n\
                       /X Do /X Do \nendstream endobj\n\
                       11 0 obj <</PatternType 1/PaintType 1/BBox [0 0 5 5]/XStep 5/YStep 5\
                       /Resources <</Pattern <</P 11 0 R>> >>/Length 35>> stream\n\
                       /Pattern cs /P scn 0 0 5 5 re f    \nendstream endobj";
        let (page, losses) = page_with("", resources, "/X Do /Pattern cs /P scn 0 0 90 90 re f 0 g 0 0 9 9 re f", objects);
        assert_eq!(items(&page).len(), 1);
        assert_eq!(losses, ["object that holds itself left out (3 times)"]);
    }

    #[test]
    fn pictures_made_here_reach_into_the_bleed() {
        let resources = "/Pattern <</P <</PatternType 2/Shading <</ShadingType 3/ColorSpace/DeviceGray/Coords [40 50 0 50 50 99]\
                         /Function <</FunctionType 2/Domain [0 1]/C0 [0]/C1 [1]/N 1>>/Extend [true true]>> >> >>";
        let sizes = "/MediaBox [-9 -9 109 109]/TrimBox [0 0 100 100]";
        let (page, _) = page_with(sizes, resources, "/Pattern cs /P scn -9 -9 118 118 re f", "");
        let area = Bounds::of_item(&items(&page)[0]).expect("a picture");
        assert!(area.left < -8.9 && area.bottom < -8.9 && area.right > 108.9 && area.top > 108.9, "{area:?}");
    }

    #[test]
    fn rings_around_one_middle_stay_a_gradient() {
        let read = |coords: &str, goes_on: &str| {
            let function = "/Function <</FunctionType 2/Domain [0 1]/C0 [0]/C1 [1]/N 1>>";
            let shading = format!(
                "/Shading <</S <</ShadingType 3/ColorSpace/DeviceGray/Coords [{coords}]/Extend [{goes_on}]{function}>> >>"
            );
            let (page, losses) = page_with("", &shading, "q 10 10 80 80 re W n 2 0 0 1 0 0 cm /S sh Q", "");
            let [Item::Shape(shape)] = items(&page) else { return None };
            let Some(Paint::Gradient(gradient)) = shape.fill.as_ref().map(|fill| &fill.paint) else { return None };
            assert!(losses.is_empty(), "{losses:?}");
            let stops = gradient.stops.iter().map(|stop| (stop.at, stop.color)).collect::<Vec<_>>();
            Some((gradient.clone(), stops, Bounds::of_path(&shape.path).expect("a path")))
        };
        let gray = Color::Gray;
        let (gradient, stops, _) = read("20 50 10 20 50 40", "true true").expect("a gradient");
        assert_eq!(gradient.kind, GradientKind::Round);
        let places = [gradient.start, gradient.end, gradient.across].map(|point| (point.x, point.y));
        assert_eq!(places, [(40.0, 50.0), (120.0, 50.0), (0.0, 40.0)]);
        assert_eq!(stops, [(0.0, gray(0.0)), (0.25, gray(0.0)), (1.0, gray(1.0))]);
        // From the outside to the middle is the same with the colours the other way round.
        let (gradient, stops, bounds) = read("20 50 40 20 50 0", "true true").expect("a gradient");
        assert_eq!((gradient.end.x, stops), (120.0, vec![(0.0, gray(1.0)), (1.0, gray(0.0))]));
        assert_eq!(bounds, Bounds { left: 10.0, bottom: 10.0, right: 90.0, top: 90.0 });
        // One that stops at its last ring paints that far only.
        let (.., bounds) = read("25 50 0 25 50 10", "false false").expect("a gradient");
        assert_eq!(bounds, Bounds { left: 30.0, bottom: 40.0, right: 70.0, top: 60.0 });
        // Neither rings around different middles nor a hole.
        assert!(read("20 50 0 30 50 40", "true true").is_none());
        assert!(read("20 50 10 20 50 40", "false true").is_none());
    }

    #[test]
    fn a_straight_line_with_a_gradient_becomes_a_box() {
        let resources = "/Pattern <</P <</PatternType 2/Shading <</ShadingType 2/ColorSpace/DeviceGray/Coords [0 0 0 90]\
                         /Function <</FunctionType 2/Domain [0 1]/C0 [0]/C1 [1]/N 1>>/Extend [true true]>> >> >>";
        let (page, losses) = page_with("", resources, "/Pattern CS /P SCN 4 w 10 10 m 10 90 l S", "");
        assert!(losses.is_empty(), "{losses:?}");
        let [Item::Shape(Shape { path, fill: Some(Fill { paint: Paint::Gradient(_), .. }), stroke: None, .. })] = items(&page)
        else {
            panic!("not a box with a gradient")
        };
        assert_eq!(Bounds::of_path(path), Some(Bounds { left: 8.0, bottom: 10.0, right: 12.0, top: 90.0 }));
        let (_, losses) = page_with("", resources, "/Pattern CS /P SCN 4 w 10 10 m 10 90 l 50 90 l S", "");
        assert_eq!(losses, ["outline with a gradient or pattern written as a filled shape"]);
    }

    #[test]
    fn the_opacity_of_a_group_goes_to_its_objects() {
        let resources = "/ExtGState <</G <</ca .5/CA .5/BM/Multiply>>>> /XObject <</X 10 0 R>>";
        let group = |second: &str| {
            let content = format!("0 0 9 9 re f {second} 9 9 re f");
            let form = format!(
                "10 0 obj <</Type/XObject/Subtype/Form/BBox [0 0 50 50]/Group <</S/Transparency>>/Length {}>> stream\n\
                 {content}\nendstream endobj",
                content.len()
            );
            let (page, losses) = page_with("", resources, "/G gs /X Do", &form);
            let inside = match items(&page) {
                [Item::Group(inside)] => inside,
                alone => alone,
            };
            for item in inside {
                let Item::Shape(shape) = item else { panic!("not a shape") };
                assert_eq!(shape.mix, Mix { opacity: 0.5, blend: Blend::Multiply });
            }
            (inside.len(), losses)
        };
        assert_eq!(group("20 20"), (2, vec![]));
        let joined = "objects of one colour joined into one, so that they do not show through each other";
        assert_eq!(group("5 5"), (1, vec![joined.to_owned()]));
        let (count, losses) = group("1 g 5 5");
        assert_eq!(count, 2);
        assert_eq!(losses, ["opacity or blend mode of a group given to each of its objects"]);
    }

    #[test]
    fn damaged_files_are_refused_or_read_but_never_crash() {
        let resources = "/Font <</F <</Type/Font/Subtype/Type1/BaseFont/Arial/Encoding/WinAnsiEncoding>> >> /XObject <</X 10 0 R/I 11 0 R>>\
                         /Shading <</S 12 0 R/R <</ShadingType 3/ColorSpace/DeviceGray/Coords [1 0 0 0 0 9]/Function 13 0 R>> >>";
        let objects = "10 0 obj <</Subtype/Form/BBox [0 0 50 50]/Length 5>> stream\n/X Do\nendstream endobj\n\
                       11 0 obj <</Subtype/Image/Width 3/Height 2/BitsPerComponent 4/ColorSpace[/Indexed/DeviceRGB 1 <000000FFFFFF>]\
                       /Mask [0 0]/Length 4>> stream\nABCD\nendstream endobj\n\
                       12 0 obj <</ShadingType 2/ColorSpace/DeviceGray/Coords [0 0 9 9]/Function 13 0 R>> endobj\n\
                       13 0 obj <</FunctionType 2/Domain [0 1]/C0 [0]/C1 [1]/N 1>> endobj";
        let content = "/OC /A BDC q 0 0 9 9 re W n BT /F 9 Tf [(A) 3 <42>] TJ ET /X Do 1 2 3 4 5 6 c B* Q EMC \
                       q 9 1 2 9 3 3 cm /I Do 0 0 m 1 0 l 0 1 l W n /S sh /R sh BI /W 2 /H 1 /IM true ID @ EI Q";
        let whole = pdf("", resources, content, objects);
        let (sound, losses) = read(whole.clone(), "sound", Choices::default()).unwrap();
        assert_eq!(sound.pages[0].layers.len(), 2);
        let losses: Vec<_> = losses.into_iter().map(|loss| loss.what).collect();
        assert_eq!(
            losses,
            ["gradient of a kind that CorelDRAW does not have written as a picture", "object that holds itself left out"]
        );
        let mut random = 7_u32;
        let mut next = |below: usize| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 8) as usize % below
        };
        for _ in 0..3000 {
            let mut data = whole.clone();
            for _ in 0..=next(4) {
                let at = next(data.len());
                match next(3) {
                    0 => data[at] = next(256) as u8,
                    1 => data.truncate(at.max(20)),
                    _ => drop(data.drain(at..(at + next(30)).min(data.len()))),
                }
                if data.is_empty() {
                    break;
                }
            }
            let _ = read(data, "damaged", Choices::default());
        }
    }
}
