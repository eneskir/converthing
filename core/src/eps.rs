//! Writes pages as EPS files, which can hold neither layers nor anything see-through. Shapes stay shapes with their own
//! colours; only where something shows through something else does the file hold dots.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::slice;

use crate::deflate;
use crate::document::{Loss, times};
use crate::error::{Error, Result};
use crate::fonts::words::Fonts;
use crate::matrix::{Bounds, Matrix};
use crate::pdf::{color_words, exact, line_words, number, numbers, put_path, shading};
use crate::raster::{Canvas, Space, in_bands, outline_path};
use crate::vector::{
    Clip, Color, Drawing, Fill, FillRule, Image, Item, Mix, Page, Paint, Picture, Pixels, Segment, Shape, TextLine, layer_path,
};

const ONE_LAYER: &str = "layers joined into one";
const HIDDEN: &str = "hidden layer left out";
const AS_CURVES: &str = "text written as curves, so that it looks the same everywhere";
const OTHER_FONT: &str = "text shown with another font: its own is not on this computer";
const NO_FONT: &str = "text left out: no font on this computer can stand in for its own";
const SEEN_THROUGH: &str = "transparent parts written as pictures: EPS has no transparency";
const FOR_SCREENS: &str = "gradient between screen and print colours written in screen colours";

/// The words of a PDF page, for printers.
const WORDS: &str = "/m{moveto}bind def/l{lineto}bind def/c{curveto}bind def/h{closepath}bind def/q{gsave}bind def\
/Q{grestore}bind def/g{setgray}bind def/rg{setrgbcolor}bind def/k{setcmykcolor}bind def/f{fill}bind def/f*{eofill}bind def\n\
/S{stroke}bind def/W{clip newpath}bind def/W*{eoclip newpath}bind def/w{setlinewidth}bind def/J{setlinecap}bind def\
/j{setlinejoin}bind def/M{setmiterlimit}bind def/d{setdash}bind def/o{setoverprint}bind def\n\
/cm{6 array astore concat}bind def/sh{shfill}bind def\n";

/// Something that is painted at once, and what it shows in, from the outside in.
struct Leaf<'a> {
    clips: Vec<&'a Clip>,
    item: &'a Item,
}

/// A part of the page that has to become dots, with everything up to the last of its leaves.
struct Region {
    bounds: Bounds,
    leaves: Vec<usize>,
}

/// Every page as a file of its own in the folder `output`, or the first one as the file `output`.
pub fn write_all(drawing: &mut Drawing, name: &str, output: &Path, is_folder: bool) -> Result<Vec<Loss>> {
    let many = drawing.pages.len() > 1;
    let title = if drawing.title.is_empty() { name } else { &drawing.title }.to_owned();
    let (mut fonts, mut losses) = (Fonts::default(), Vec::new());
    for (index, page) in drawing.pages.iter_mut().enumerate().take(if is_folder { usize::MAX } else { 1 }) {
        let file = if is_folder { output.join(format!("{name}-{}.eps", index + 1)) } else { output.to_owned() };
        let mut told = Vec::new();
        if page.layers.iter().filter(|layer| layer.visible).count() > 1 {
            told.push(Loss { layer: String::new(), what: ONE_LAYER.to_owned() });
        }
        for layer in &mut page.layers {
            let mut lose = |what: &str, count: usize| {
                if count > 0 {
                    told.push(Loss { layer: layer_path(many, index, &layer.name), what: times(what, count) });
                }
            };
            if !layer.visible {
                lose(HIDDEN, 1);
                continue;
            }
            let (mut curves, mut others, mut none) = (0, 0, 0);
            each_line(&layer.items, &mut |line| {
                let is_other = fonts.of(&line.face).map(|(_, is_other)| *is_other);
                match is_other.filter(|_| line.outline.is_none()) {
                    Some(true) => others += 1,
                    None if line.outline.is_none() => none += 1,
                    _ => curves += 1,
                }
            });
            fonts.draw(&mut layer.items);
            lose(AS_CURVES, curves);
            lose(OTHER_FONT, others);
            lose(NO_FONT, none);
        }
        page.layers.retain(|layer| layer.visible);
        let mut file = BufWriter::new(File::create(file)?);
        let seen = write(page, &title, &mut file)?;
        file.flush()?;
        for (what, count) in [SEEN_THROUGH, FOR_SCREENS].into_iter().zip(seen).filter(|(_, count)| *count > 0) {
            told.push(Loss { layer: layer_path(many, index, "").trim_end_matches('/').to_owned(), what: times(what, count) });
        }
        losses.extend(told.into_iter().filter(|loss| !loss.layer.is_empty() || !losses.contains(loss)).collect::<Vec<_>>());
    }
    if drawing.pages.is_empty() { Err(Error::NoDrawing) } else { Ok(losses) }
}

fn each_line(items: &[Item], look: &mut impl FnMut(&TextLine)) {
    for item in items {
        match item {
            Item::Text(line) if !line.text.trim().is_empty() => look(line),
            Item::Group(group) => each_line(&group.items, look),
            Item::Clip(clip) => each_line(&clip.items, look),
            _ => {}
        }
    }
}

fn leaves<'a>(items: &'a [Item], clips: &mut Vec<&'a Clip>, out: &mut Vec<Leaf<'a>>) {
    for item in items {
        match item {
            Item::Group(group) if !group.is_one() || !group.items.is_empty() && !is_seen_through(item) => {
                leaves(&group.items, clips, out);
            }
            Item::Clip(clip) => {
                clips.push(clip);
                leaves(&clip.items, clips, out);
                clips.pop();
            }
            _ => out.push(Leaf { clips: clips.clone(), item }),
        }
    }
}

/// Whether what lies under it plays a part in how it looks.
fn is_seen_through(item: &Item) -> bool {
    match item {
        Item::Shape(shape) => shape.mix != Mix::SOLID,
        Item::Text(line) => line.mix != Mix::SOLID,
        Item::Picture(picture) => picture.mix != Mix::SOLID || has_soft_dots(&picture.image),
        Item::Clip(clip) => clip.items.iter().any(is_seen_through),
        Item::Group(group) => group.mix != Mix::SOLID || group.veil.is_some() || group.items.iter().any(is_seen_through),
    }
}

fn has_soft_dots(image: &Image) -> bool {
    image.alpha.as_ref().is_some_and(|alpha| alpha.iter().any(|solid| !matches!(solid, 0 | 255)))
}

impl Leaf<'_> {
    fn reached(&self) -> Option<Bounds> {
        self.clips.iter().try_fold(self.item.reached()?, |bounds, clip| Some(bounds.common(Bounds::of_path(&clip.path)?)))
    }

    /// The same as an item that shows by itself.
    fn whole(&self) -> Item {
        self.clips.iter().rev().fold(self.item.clone(), |item, clip| {
            Item::Clip(Clip { path: clip.path.clone(), rule: clip.rule, items: vec![item] })
        })
    }

    /// What it is painted with, and where, if that is one paint within one edge.
    fn cut(&self) -> Option<(Vec<Segment>, FillRule, Paint, Mix)> {
        match self.item {
            Item::Shape(Shape { path, fill: Some(fill), stroke: None, mix, .. }) => {
                Some((path.clone(), fill.rule, fill.paint.clone(), *mix))
            }
            Item::Shape(Shape { path, fill: None, stroke: Some(stroke), mix, .. }) => {
                Some((outline_path(path, stroke), FillRule::NonZero, Paint::Color(stroke.color), *mix))
            }
            Item::Text(line) => Some((line.outline.clone()?, FillRule::NonZero, Paint::Color(line.color), line.mix)),
            _ => None,
        }
    }
}

fn is_empty(bounds: Bounds) -> bool {
    bounds.right <= bounds.left || bounds.top <= bounds.bottom
}

/// Where the page needs dots. Parts that lie on each other become one, as dots of dots would lose twice.
fn regions(leaves: &[Leaf], page: Bounds) -> Vec<Region> {
    /// Of the smaller one.
    const MUCH: f64 = 0.5;
    let area = |bounds: Bounds| if is_empty(bounds) { 0.0 } else { (bounds.right - bounds.left) * (bounds.top - bounds.bottom) };
    let mut regions: Vec<Region> = Vec::new();
    for (index, leaf) in leaves.iter().enumerate().filter(|(_, leaf)| is_seen_through(leaf.item)) {
        let Some(bounds) = leaf.reached().map(|bounds| bounds.common(page)).filter(|bounds| !is_empty(*bounds)) else { continue };
        let mut own = Region { bounds, leaves: vec![index] };
        while let Some(other) = regions
            .iter()
            .position(|other| area(other.bounds.common(own.bounds)) > MUCH * area(other.bounds).min(area(own.bounds)))
        {
            let other = regions.swap_remove(other);
            own.bounds = own.bounds.with(other.bounds);
            own.leaves.extend(other.leaves);
        }
        own.leaves.sort_unstable();
        regions.push(own);
    }
    regions
}

/// Lines of text as long as a printer may read them.
fn put_dots(bytes: &[u8], out: &mut Vec<u8>) {
    const LINE: usize = 100;
    let packed = deflate::zlib(bytes);
    let mut length = 0;
    for four in packed.chunks(4) {
        let mut whole = [0; 4];
        whole[..four.len()].copy_from_slice(four);
        let value = u32::from_be_bytes(whole);
        let digits = [52_200_625, 614_125, 7_225, 85, 1].map(|place| b'!' + (value / place % 85) as u8);
        if value == 0 && four.len() == 4 {
            out.push(b'z');
            length += 1;
        } else {
            out.extend(&digits[..=four.len()]);
            length += four.len() + 1;
        }
        if length >= LINE {
            out.push(b'\n');
            length = 0;
        }
    }
    out.extend(b"~>\n");
}

fn put_image(image: &Image, out: &mut Vec<u8>) {
    let (space, count, dots) = match &image.pixels {
        Pixels::Rgb(dots) => ("/DeviceRGB", 3, dots),
        Pixels::Cmyk(dots) => ("/DeviceCMYK", 4, dots),
    };
    let (width, height) = (image.width, image.height);
    let size =
        format!("/ImageType 1/Width {width}/Height {height}/BitsPerComponent 8/ImageMatrix[{width} 0 0 -{height} 0 {height}]");
    let source = "/DataSource currentfile/ASCII85Decode filter/FlateDecode filter";
    let decode = "0 1 ".repeat(count);
    out.extend(format!("{space} setcolorspace\n").as_bytes());
    match &image.alpha {
        // Each dot begins with whether it is left out.
        Some(alpha) => {
            let head = format!(
                "<</ImageType 3/InterleaveType 1/DataDict<<{size}/Decode[{decode}]{source}>>/MaskDict<<{size}/Decode[1 0]>>>>image\n"
            );
            out.extend(head.as_bytes());
            let dots: Vec<u8> = alpha
                .iter()
                .zip(dots.chunks_exact(count))
                .flat_map(|(solid, dot)| [slice::from_ref(solid), dot].concat())
                .collect();
            put_dots(&dots, out);
        }
        None => {
            out.extend(format!("<<{size}/Decode[{decode}]{source}>>image\n").as_bytes());
            put_dots(dots, out);
        }
    }
}

/// What a page is written into, and the edges that are in force there.
struct Paper<'a> {
    out: Vec<u8>,
    clips: Vec<&'a Clip>,
    /// How many gradients run between print and screen colours.
    mixed: usize,
}

impl<'a> Paper<'a> {
    fn say(&mut self, words: &str) {
        self.out.extend(words.as_bytes());
    }

    fn show_in(&mut self, clips: &[&'a Clip]) {
        let same = self.clips.iter().zip(clips).take_while(|(a, b)| std::ptr::eq::<Clip>(**a, **b)).count();
        for _ in same..self.clips.len() {
            self.say("Q\n");
        }
        self.clips.truncate(same);
        for clip in &clips[same..] {
            self.say("q\n");
            self.path(&clip.path);
            self.say(if clip.rule == FillRule::EvenOdd { "W*\n" } else { "W\n" });
            self.clips.push(clip);
        }
    }

    fn path(&mut self, path: &[Segment]) {
        let mut words = String::new();
        put_path(path, &mut words);
        self.say(&words);
    }

    /// Fills the path that is there, and forgets it.
    fn fill(&mut self, fill: &Fill) {
        let is_even_odd = fill.rule == FillRule::EvenOdd;
        match &fill.paint {
            Paint::Color(color) => {
                self.say(&color_words(*color, false));
                self.say(if is_even_odd { "f*\n" } else { "f\n" });
            }
            Paint::Gradient(gradient) => {
                let (shading, place, is_mixed) = shading(gradient);
                self.mixed += usize::from(is_mixed);
                let clip = if is_even_odd { "W*" } else { "W" };
                self.say(&format!("q {clip} {} cm {shading} sh Q newpath\n", exact(place)));
            }
        }
    }

    fn overprint(&mut self, is_over: bool, paint: impl FnOnce(&mut Self)) {
        if is_over {
            self.say("true o\n");
        }
        paint(self);
        if is_over {
            self.say("false o\n");
        }
    }

    fn item(&mut self, item: &Item) {
        match item {
            Item::Shape(shape) => {
                if shape.path.is_empty() {
                    return;
                }
                if let Some(fill) = &shape.fill {
                    self.overprint(fill.overprint, |paper| {
                        paper.path(&shape.path);
                        paper.fill(fill);
                    });
                }
                if let Some(stroke) = &shape.stroke {
                    self.overprint(stroke.overprint, |paper| {
                        paper.say(&line_words(stroke));
                        paper.say(&color_words(stroke.color, false));
                        paper.path(&shape.path);
                        paper.say("S\n");
                    });
                }
            }
            Item::Text(line) => {
                if let Some(outline) = line.outline.as_ref().filter(|outline| !outline.is_empty()) {
                    let fill = Fill { paint: Paint::Color(line.color), rule: FillRule::NonZero, overprint: line.overprint };
                    self.overprint(line.overprint, |paper| {
                        paper.path(outline);
                        paper.fill(&fill);
                    });
                }
            }
            Item::Picture(picture) => self.picture(picture),
            Item::Group(group) => group.items.iter().for_each(|item| self.item(item)),
            Item::Clip(_) => {}
        }
    }

    fn picture(&mut self, picture: &Picture) {
        self.say("q\n");
        if let Some(crop) = &picture.crop {
            self.path(crop);
            self.say("W\n");
        }
        self.say(&format!("{} cm\n", exact(Matrix(picture.matrix))));
        put_image(&picture.image, &mut self.out);
        self.say("Q\n");
    }
}

/// The one colour that a part of the page has under everything after `under`, if it has only one. White where nothing lies.
fn even_ground(under: &[Item], bounds: Bounds, space: Space) -> Option<[f32; 4]> {
    const SIDE: f64 = 160.0;
    const SAME: f32 = 0.003;
    let (wide, high) = (bounds.right - bounds.left, bounds.top - bounds.bottom);
    let side = |length: f64| (length / wide.max(high) * SIDE).ceil().max(1.0) as u32;
    let size = (side(wide), side(high));
    let mut canvas = Canvas::new(crate::raster::pixels_of(bounds, size), size, space)?;
    canvas.draw(under);
    let first = on_paper(canvas.dots()[0], space);
    let is_same = |dot: &[f32; 5]| on_paper(*dot, space).iter().zip(first).all(|(a, b)| (a - b).abs() <= SAME);
    canvas.dots().iter().all(is_same).then_some(first)
}

/// Paper is white where nothing covers it.
fn on_paper([a, b, c, d, solid]: [f32; 5], space: Space) -> [f32; 4] {
    match space {
        Space::Rgb => [a + 1.0 - solid, b + 1.0 - solid, c + 1.0 - solid, 0.0],
        Space::Cmyk => [a, b, c, d],
    }
}

fn as_color(parts: [f32; 4], space: Space) -> Color {
    // What is as good as nothing should not reach a plate.
    let tidy = |part: f32| (f64::from(part.clamp(0.0, 1.0)) * 1e4).round() / 1e4;
    match (space, parts.map(tidy)) {
        (Space::Rgb, [r, g, b, _]) => Color::Rgb([r, g, b]),
        (Space::Cmyk, inks) => Color::Cmyk(inks),
    }
}

fn square(bounds: Bounds) -> Vec<Segment> {
    let Bounds { left, bottom, right, top } = bounds;
    let at = |x, y| crate::vector::Point { x, y };
    vec![
        Segment::Move(at(left, bottom)),
        Segment::Line(at(right, bottom)),
        Segment::Line(at(right, top)),
        Segment::Line(at(left, top)),
        Segment::Close,
    ]
}

impl Region {
    /// Writes what the part of the page looks like once its last leaf is painted. Says whether it had to become dots.
    fn write<'a>(&self, leaves: &[Leaf<'a>], paper: &mut Paper<'a>) -> bool {
        let last = *self.leaves.last().unwrap_or(&0);
        let touches = |leaf: &&Leaf| leaf.reached().is_some_and(|bounds| !is_empty(bounds.common(self.bounds)));
        let mut under: Vec<Item> = leaves[..last].iter().filter(touches).map(Leaf::whole).collect();
        let leaf = &leaves[last];
        let cut = leaf.cut().filter(|_| self.leaves.len() == 1);
        // Everything beside the edge has the same paint, so that no dot on the edge shows what lies beside it.
        let around = |paint: Paint, mix: Mix| {
            let fill = Some(Fill { paint, rule: FillRule::NonZero, overprint: false });
            Item::Shape(Shape { path: square(self.bounds.grown(2.0)), fill, stroke: None, mix, name: None })
        };
        if let Some((path, rule, Paint::Color(color), mix)) = &cut {
            let space = if under.is_empty() { Space::of(slice::from_ref(leaf.item)) } else { Space::of(&under) };
            let space = if space == Space::Cmyk { Space::of(slice::from_ref(leaf.item)) } else { space };
            if let Some(ground) = even_ground(&under, self.bounds, space)
                && let Some(mut canvas) =
                    Canvas::new(Matrix([1.0, 0.0, 0.0, 1.0, -self.bounds.left, -self.bounds.bottom]), (1, 1), space)
            {
                canvas.fill(as_color(ground, space));
                canvas.draw(&[around(Paint::Color(*color), *mix)]);
                let paint = Paint::Color(as_color(on_paper(canvas.dots()[0], space), space));
                paper.show_in(&leaf.clips);
                paper.path(path);
                paper.fill(&Fill { paint, rule: *rule, overprint: false });
                return false;
            }
        }
        let has_edges = under.iter().any(|item| !matches!(item, Item::Picture(_)));
        match cut {
            Some((path, rule, paint, mix)) => {
                under.push(around(paint, mix));
                paper.show_in(&leaf.clips);
                paper.say("q\n");
                paper.path(&path);
                paper.say(if rule == FillRule::EvenOdd { "W*\n" } else { "W\n" });
            }
            None => {
                under.push(leaf.whole());
                paper.show_in(&[]);
                paper.say("q\n");
            }
        }
        paper.picture(&dots(&under, self.bounds, has_edges));
        paper.say("Q\n");
        true
    }
}

/// The part of the page as a picture on white paper.
fn dots(items: &[Item], bounds: Bounds, has_edges: bool) -> Picture {
    const PRINT: f64 = 300.0;
    const FINE: f64 = 600.0;
    const POINTS: f64 = 72.0;
    /// How many dots a fine picture may have, and any.
    const MOST: [f64; 2] = [24e6, 60e6];
    let (wide, high) = (bounds.right - bounds.left, bounds.top - bounds.bottom);
    let count = |dpi: f64| wide * high * (dpi / POINTS).powi(2);
    let dpi = if has_edges && count(FINE) <= MOST[0] { FINE } else { PRINT.min(PRINT * (MOST[1] / count(PRINT)).sqrt()) };
    let side = |length: f64| (length * dpi / POINTS).ceil().max(1.0) as u32;
    let size = (side(wide), side(high));
    let space = Space::of(items);
    let mut colors = Vec::new();
    in_bands(crate::raster::pixels_of(bounds, size), size, space, &|canvas| canvas.draw(items), |canvas| {
        let level = |part: f32| (part.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let channels = if space == Space::Rgb { 3 } else { 4 };
        colors.extend(canvas.dots().iter().flat_map(|dot| on_paper(*dot, space).into_iter().take(channels).map(level)));
    });
    let pixels = if space == Space::Rgb { Pixels::Rgb(colors) } else { Pixels::Cmyk(colors) };
    let image = Image { width: size.0, height: size.1, pixels, alpha: None };
    let matrix = [wide, 0.0, 0.0, high, bounds.left, bounds.bottom];
    Picture { image: image.into(), matrix, crop: None, mix: Mix::SOLID, name: None }
}

/// A small picture of the page as TIFF, for programs that cannot draw the file.
fn preview(page: &Page, whole: Bounds) -> Vec<u8> {
    const LONGEST: f64 = 1024.0;
    let longest = whole.right.max(whole.top);
    let side = |length: f64| (length * (LONGEST / longest).min(2.0)).round().max(1.0) as u32;
    let size = (side(whole.right), side(whole.top));
    let mut colors = Vec::new();
    let draw = |canvas: &mut Canvas| page.layers.iter().for_each(|layer| canvas.draw(&layer.items));
    in_bands(crate::raster::pixels_of(whole, size), size, Space::Rgb, &draw, |canvas| {
        let level = |part: f32| (part.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        colors.extend(canvas.dots().iter().flat_map(|dot| on_paper(*dot, Space::Rgb).into_iter().take(3).map(level)));
    });
    const SHORT: u16 = 3;
    const LONG: u16 = 4;
    const HEAD: u32 = 8;
    let count = colors.len() as u32;
    // The three depths lie behind the dots.
    let entries: [(u16, u16, u32, u32); 10] = [
        (256, LONG, 1, size.0),
        (257, LONG, 1, size.1),
        (258, SHORT, 3, HEAD + count),
        (259, SHORT, 1, 1),
        (262, SHORT, 1, 2),
        (273, LONG, 1, HEAD),
        (277, SHORT, 1, 3),
        (278, LONG, 1, size.1),
        (279, LONG, 1, count),
        (284, SHORT, 1, 1),
    ];
    let mut out = b"II*\0".to_vec();
    out.extend((HEAD + count + 6 + count % 2).to_le_bytes());
    out.extend(colors);
    out.extend([8_u16; 3].map(u16::to_le_bytes).concat());
    out.extend(vec![0; count as usize % 2]);
    out.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, count, value) in entries {
        out.extend([tag, kind].map(u16::to_le_bytes).concat());
        out.extend([count, value].map(u32::to_le_bytes).concat());
    }
    out.extend([0; 4]);
    out
}

/// Tells how many parts of the page became dots, and how many gradients changed.
fn write(page: &Page, title: &str, out: &mut impl Write) -> Result<[usize; 2]> {
    if !(page.width > 0.0 && page.height > 0.0) {
        return Err(Error::NoDrawing);
    }
    let whole = Bounds { left: 0.0, bottom: 0.0, right: page.width, top: page.height };
    let mut all = Vec::new();
    page.layers.iter().for_each(|layer| leaves(&layer.items, &mut Vec::new(), &mut all));
    let regions = regions(&all, whole);
    let mut paper = Paper { out: Vec::new(), clips: Vec::new(), mixed: 0 };
    let (mut head, sides) = (String::new(), numbers(&[0.0, 0.0, page.width, page.height]));
    let title: String =
        title.chars().map(|letter| if letter.is_ascii_graphic() || letter == ' ' { letter } else { '?' }).take(200).collect();
    let _ = write!(
        head,
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 {} {}\n%%HiResBoundingBox: {sides}\n%%Title: {title}\n%%Creator: Converthing\n\
         %%LanguageLevel: 3\n%%DocumentData: Clean7Bit\n%%Pages: 1\n%%EndComments\n%%BeginProlog\n/Converthing 40 dict def \
         Converthing begin\n{WORDS}end\n%%EndProlog\n%%Page: 1 1\nConverthing begin\nq 0 0 {} {} rectclip\n",
        page.width.ceil(),
        page.height.ceil(),
        number(page.width),
        number(page.height),
    );
    paper.say(&head);
    let mut count = 0;
    for (index, leaf) in all.iter().enumerate() {
        if let Some(region) = regions.iter().find(|region| region.leaves.last() == Some(&index)) {
            count += usize::from(region.write(&all, &mut paper));
        } else if !regions.iter().any(|region| region.leaves.contains(&index)) && !is_seen_through(leaf.item) {
            paper.show_in(&leaf.clips);
            paper.item(leaf.item);
        }
    }
    paper.show_in(&[]);
    paper.say("Q\nend\nshowpage\n%%EOF\n");
    let preview = preview(page, whole);
    const HEAD: usize = 30;
    out.write_all(&[0xC5, 0xD0, 0xD3, 0xC6])?;
    for number in [HEAD, paper.out.len(), 0, 0, HEAD + paper.out.len(), preview.len()] {
        out.write_all(&u32::try_from(number).map_err(|_| Error::Unsupported("an EPS file over 4 GB".into()))?.to_le_bytes())?;
    }
    out.write_all(&[0xFF, 0xFF])?;
    out.write_all(&paper.out)?;
    out.write_all(&preview)?;
    Ok([count, paper.mixed])
}
