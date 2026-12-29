//! Writes the pages: what is painted on them, what it means, where links lead, and what the file says of itself.

use std::collections::HashMap;
use std::io::{self, Write};
use std::rc::Rc;

use super::pages::Page;
use super::tree::{Slot, Tree, put_text};
use super::{Colour, Manner, PAPER, Paint, Run, Setter, Style, TEXT, short};
use crate::hands;
use crate::matrix::Bounds;
use crate::pdf::{Id, Writer, deflated, put_string};
use crate::xml::escaped;

/// Where the number of a page stands.
const FOLIO: f64 = 789.0;

#[derive(Default)]
struct Ink {
    page: usize,
    out: Vec<u8>,
    /// The slot of every mark by its number.
    marks: Vec<Slot>,
    /// What is open: a slot, or something that is only there for the eye.
    open: Option<Option<Slot>>,
    font: Option<(u8, f64)>,
    colour: Option<Colour>,
    faces: Vec<u8>,
    pictures: Vec<usize>,
}

/// A line of the table of contents, and the lines below it.
struct Mark {
    level: u8,
    title: Rc<str>,
    page: usize,
    y: f64,
    kids: Vec<Mark>,
}

/// An annotation that waits for the places of all pages.
struct Link {
    page: usize,
    sides: [f64; 4],
    target: Rc<str>,
    slot: Option<Slot>,
}

pub fn write<W: Write>(mut writer: Writer<W>, mut setter: Setter, pages: Vec<Page>, title: &str) -> io::Result<()> {
    let tree = writer.reserve();
    let structure = writer.reserve();
    let ids: Vec<Id> = pages.iter().map(|_| writer.reserve()).collect();
    let mut places: HashMap<Rc<str>, (usize, f64)> = HashMap::new();
    let mut marks: Vec<Mark> = Vec::new();
    let mut links: Vec<Link> = Vec::new();
    let mut inks: Vec<Ink> = Vec::new();
    let count = pages.len();
    for (at, page) in pages.into_iter().enumerate() {
        let mut ink = Ink { page: at, ..Ink::default() };
        for part in page.parts {
            if matches!(part.what, Paint::Letters(_) | Paint::Fill { .. } | Paint::Picture { .. }) {
                ink.begin(&mut setter.tree, part.slot);
            }
            match part.what {
                Paint::Letters(run) => ink.letters(&run, part.x, part.y),
                Paint::Fill { width, height, colour } => ink.area([part.x, part.y, width, height], colour),
                Paint::Picture { picture, width, height } => {
                    let bounds = setter.pictures.get(picture).map(|(_, bounds)| bounds);
                    bounds.into_iter().for_each(|bounds| ink.picture(picture, bounds, [part.x, part.y, width, height]));
                }
                Paint::Link { width, height, target } => {
                    let sides = [part.x, PAPER.1 - part.y - height, part.x + width, PAPER.1 - part.y];
                    links.push(Link { page: at, sides, target, slot: part.slot });
                }
                Paint::Place(name) => {
                    places.entry(name).or_insert((at, part.y));
                }
                Paint::Heading { level, title } => {
                    put_mark(&mut marks, Mark { level, title, page: at, y: part.y, kids: Vec::new() })
                }
            }
        }
        if count > 1 {
            ink.folio(&mut setter);
        }
        ink.close();
        inks.push(ink);
    }

    let mut annotations: Vec<Vec<Id>> = vec![Vec::new(); count];
    let mut slots: Vec<Slot> = Vec::new();
    for link in links {
        let Some(goal) = goal(&link.target, &places, &ids) else { continue };
        let Some(slot) = link.slot else { continue };
        let number = count + slots.len();
        let sides = link.sides.map(short).join(" ");
        let mut body = format!("<</Type/Annot/Subtype/Link/Rect[{sides}]/Border[0 0 0]/F 4/StructParent {number}").into_bytes();
        body.extend(goal);
        body.extend(b">>");
        let id = writer.object(body)?;
        slots.push(slot);
        setter.tree.link(slot, id);
        annotations[link.page].push(id);
    }

    let packed = hands::beside(count, |at| deflated(&inks[at].out));
    for (at, (ink, content)) in inks.iter().zip(packed).enumerate() {
        let content = writer.stream("/Filter/FlateDecode", &content)?;
        let mut resources = String::from("/Font<<");
        for face in &ink.faces {
            resources += &format!("/F{face} {} 0 R", setter.cast.id(*face, &mut writer));
        }
        resources += ">>";
        if !ink.pictures.is_empty() {
            let one = |at: &usize| setter.pictures.get(*at).map(|(id, _)| format!("/P{at} {id} 0 R")).unwrap_or_default();
            resources += &format!("/XObject<<{}>>", ink.pictures.iter().map(one).collect::<String>());
        }
        let annotations: Vec<String> = annotations[at].iter().map(|id| format!("{id} 0 R")).collect();
        let annotations = if annotations.is_empty() { String::new() } else { format!("/Annots[{}]", annotations.join(" ")) };
        let body = format!(
            "<</Type/Page/Parent {tree} 0 R/MediaBox[0 0 {} {}]/Resources<<{resources}>>/Contents {content} 0 R\
             /StructParents {at}/Tabs/S{annotations}>>",
            PAPER.0, PAPER.1
        );
        writer.fill(ids[at], body)?;
    }
    let kids: Vec<String> = ids.iter().map(|id| format!("{id} 0 R")).collect();
    writer.fill(tree, format!("<</Type/Pages/Kids[{}]/Count {count}>>", kids.join(" ")))?;
    setter.cast.write(&mut writer)?;
    let slots_of_pages: Vec<Vec<Slot>> = inks.into_iter().map(|ink| ink.marks).collect();
    setter.tree.write(&mut writer, structure, &ids, &slots_of_pages, &slots)?;

    let outlines = if marks.is_empty() { None } else { Some(contents(&marks, &ids, &mut writer)?) };
    let document = setter.document;
    let mut catalog = format!(
        "<</Type/Catalog/Pages {tree} 0 R/StructTreeRoot {structure} 0 R/MarkInfo<</Marked true>>\
         /ViewerPreferences<</DisplayDocTitle true>>/Metadata {} 0 R",
        about(&mut writer, title, &document.author, &document.language)?
    )
    .into_bytes();
    if let Some(outlines) = outlines {
        catalog.extend(format!("/Outlines {outlines} 0 R").as_bytes());
    }
    if !document.language.is_empty() {
        catalog.extend(b"/Lang");
        put_string(document.language.as_bytes(), &mut catalog);
    }
    catalog.extend(b">>");
    let catalog = writer.object(catalog)?;
    let mut info = b"<</Title".to_vec();
    put_text(title, &mut info);
    if !document.author.is_empty() {
        info.extend(b"/Author");
        put_text(&document.author, &mut info);
    }
    info.extend(b"/Producer(Converthing)>>");
    let info = writer.object(info)?;
    writer.finish(catalog, Some(info))
}

impl Ink {
    fn put(&mut self, text: &str) {
        self.out.extend(text.as_bytes());
    }

    fn close(&mut self) {
        if self.open.take().is_some() {
            self.put("EMC\n");
        }
    }

    /// Says to which slot belongs what comes now.
    fn begin(&mut self, tree: &mut Tree, slot: Option<Slot>) {
        if self.open == Some(slot) {
            return;
        }
        self.close();
        match slot {
            Some(slot) => {
                let number = self.marks.len();
                let kind = tree.mark(slot, self.page, number);
                self.marks.push(slot);
                self.put(&format!("/{kind}<</MCID {number}>>BDC\n"));
            }
            None => self.put("/Artifact BMC\n"),
        }
        self.open = Some(slot);
    }

    fn paint(&mut self, colour: Colour) {
        if self.colour == Some(colour) {
            return;
        }
        self.colour = Some(colour);
        let [red, green, blue] = colour.0;
        self.put(&if red == green && green == blue {
            format!("{} g\n", short(red))
        } else {
            format!("{} {} {} rg\n", short(red), short(green), short(blue))
        });
    }

    fn letters(&mut self, run: &Run, x: f64, y: f64) {
        /// The parts of the text size in which PDF counts.
        const FINE: f64 = 1000.0;
        self.paint(run.colour);
        self.put("BT ");
        if self.font != Some((run.face, run.size)) {
            self.font = Some((run.face, run.size));
            self.put(&format!("/F{} {} Tf ", run.face, short(run.size)));
            if !self.faces.contains(&run.face) {
                self.faces.push(run.face);
            }
        }
        self.put(&format!("{} {} Td [", short(x), short(PAPER.1 - y)));
        let mut open: Vec<u8> = Vec::new();
        // What rounding has left over so far.
        let mut rest = 0.0;
        for (at, (number, more)) in run.signs.iter().enumerate() {
            open.extend(number.to_be_bytes());
            let more = f64::from(*more) / run.size * FINE + rest;
            let whole = more.round();
            rest = more - whole;
            if whole != 0.0 && at + 1 < run.signs.len() {
                put_string(&std::mem::take(&mut open), &mut self.out);
                self.put(&(-whole).to_string());
            }
        }
        put_string(&open, &mut self.out);
        self.put("]TJ ET\n");
    }

    fn area(&mut self, [x, y, width, height]: [f64; 4], colour: Colour) {
        self.paint(colour);
        let sides = [x, PAPER.1 - y - height, width, height].map(short).join(" ");
        self.put(&format!("{sides} re f\n"));
    }

    fn picture(&mut self, at: usize, bounds: Bounds, [x, y, width, height]: [f64; 4]) {
        if !self.pictures.contains(&at) {
            self.pictures.push(at);
        }
        let across = width / (bounds.right - bounds.left);
        let up = height / (bounds.top - bounds.bottom);
        let place = [x - bounds.left * across, PAPER.1 - y - height - bounds.bottom * up].map(short).join(" ");
        self.put(&format!("q {across:.6} 0 0 {up:.6} {place} cm /P{at} Do Q\n"));
    }

    /// The number of the page, in the middle below the text.
    fn folio(&mut self, setter: &mut Setter) {
        let look = Manner { size: 9.0, colour: Colour::GREY, ..Manner::TEXT }.look(Style::default(), None);
        self.begin(&mut setter.tree, None);
        let mut run = Run { face: 0, size: look.size, colour: look.colour, signs: Vec::new() };
        let mut width = 0.0;
        for digit in (self.page + 1).to_string().chars() {
            let glyph = setter.cast.glyph(look.role, digit);
            run.face = glyph.face;
            run.signs.push((setter.cast.number(glyph, [digit, '\0', '\0']), 0.0));
            width += setter.cast.width(glyph) * look.size;
        }
        self.letters(&run, (TEXT.left + TEXT.right - width) / 2.0, FOLIO);
    }
}

/// Where a link leads, as an entry of its annotation.
fn goal(target: &str, places: &HashMap<Rc<str>, (usize, f64)>, ids: &[Id]) -> Option<Vec<u8>> {
    let Some(name) = target.strip_prefix('#') else {
        let mut out = b"/A<</Type/Action/S/URI/URI".to_vec();
        let address = address(target);
        put_string(address.as_bytes(), &mut out);
        out.extend(b">>/Contents");
        put_text(target, &mut out);
        return Some(out);
    };
    let (page, y) = places.get(name)?;
    let mut out = to(*page, *y, ids).into_bytes();
    out.extend(format!("/Contents({})", page + 1).as_bytes());
    Some(out)
}

fn to(page: usize, y: f64, ids: &[Id]) -> String {
    const ABOVE: f64 = 12.0;
    format!("/Dest[{} 0 R/XYZ 0 {} null]", ids[page], short((PAPER.1 - y + ABOVE).min(PAPER.1)))
}

/// An address in letters that every program takes.
fn address(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_graphic() && !b"<>\"{}|^`".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out += &format!("%{byte:02X}");
        }
    }
    out
}

/// Sets the line below the last one that stands above it.
fn put_mark(marks: &mut Vec<Mark>, mark: Mark) {
    match marks.last_mut() {
        Some(last) if last.level < mark.level => put_mark(&mut last.kids, mark),
        _ => marks.push(mark),
    }
}

/// Writes the table of contents. More than a few lines are folded.
fn contents<W: Write>(marks: &[Mark], pages: &[Id], writer: &mut Writer<W>) -> io::Result<Id> {
    const MOST_OPEN: usize = 40;
    fn count(marks: &[Mark]) -> usize {
        marks.iter().map(|mark| 1 + count(&mark.kids)).sum()
    }
    fn put<W: Write>(marks: &[Mark], parent: Id, is_open: bool, pages: &[Id], writer: &mut Writer<W>) -> io::Result<String> {
        let ids: Vec<Id> = marks.iter().map(|_| writer.reserve()).collect();
        for (at, mark) in marks.iter().enumerate() {
            let mut body = b"<</Title".to_vec();
            put_text(&mark.title, &mut body);
            body.extend(format!("/Parent {parent} 0 R{}", to(mark.page, mark.y, pages)).as_bytes());
            if at > 0 {
                body.extend(format!("/Prev {} 0 R", ids[at - 1]).as_bytes());
            }
            if let Some(next) = ids.get(at + 1) {
                body.extend(format!("/Next {next} 0 R").as_bytes());
            }
            if !mark.kids.is_empty() {
                let shown = if is_open { count(&mark.kids) as i64 } else { -(mark.kids.len() as i64) };
                body.extend(put(&mark.kids, ids[at], is_open, pages, writer)?.as_bytes());
                body.extend(format!("/Count {shown}").as_bytes());
            }
            body.extend(b">>");
            writer.fill(ids[at], body)?;
        }
        Ok(format!("/First {} 0 R/Last {} 0 R", ids[0], ids[ids.len() - 1]))
    }
    let id = writer.reserve();
    let whole = count(marks);
    let is_open = whole <= MOST_OPEN;
    let kids = put(marks, id, is_open, pages, writer)?;
    let shown = if is_open { whole } else { marks.len() };
    writer.fill(id, format!("<</Type/Outlines{kids}/Count {shown}>>"))?;
    Ok(id)
}

/// What programs that sort files read of it.
fn about<W: Write>(writer: &mut Writer<W>, title: &str, author: &str, language: &str) -> io::Result<Id> {
    let escaped = |text: &str| escaped(&text.chars().filter(|letter| !letter.is_control()).collect::<String>()).into_owned();
    let mut out = String::from(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">\
         <pdf:Producer>Converthing</pdf:Producer><dc:format>application/pdf</dc:format>",
    );
    out += &format!("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>", escaped(title));
    if !author.is_empty() {
        out += &format!("<dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>", escaped(author));
    }
    if !language.is_empty() {
        out += &format!("<dc:language><rdf:Bag><rdf:li>{}</rdf:li></rdf:Bag></dc:language>", escaped(language));
    }
    out += "</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"r\"?>";
    writer.stream("/Type/Metadata/Subtype/XML", out.as_bytes())
}
