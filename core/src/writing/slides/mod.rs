//! Presentations of PowerPoint, without PowerPoint: what the slides say, in the order in which they are read.

mod figure;
pub mod order;

use std::collections::HashMap;
use std::rc::Rc;

use super::docx::formula;
use super::lines::{Line, Mark, field_of, is_mono, settle_heads, stacked, unframed};
use super::picture::Album;
use super::{Align, Block, Document, Field, Marker, Piece, Shown, Source, Style, Table, What, Words, indented};
use crate::error::Result;
use crate::parts::{Parts, Tie};
use crate::xml::Element;
use order::Area;

pub const EDGES: &str = "headers, footers and page numbers are not in it";
pub const DRAWINGS: &str = "drawings and films are not in it";
pub const HIDDEN: &str = "hidden slides are not in it";
pub const NOTES: &str = "what the speaker noted is in it as quotations";
const FORMULAS: &str = "mathematical formulas are in it as plain text";
pub const FIGURES: &str = "charts and diagrams are in it as tables and lists";
const COMMENTS: &str = "the comments are not in it";
const STRANGE: &str = "pictures of a kind that only some programs can show are not in it";
const CUT: &str = "pictures that were cropped are in it whole";

/// What a level of a text says of its paragraphs, where it says it.
#[derive(Clone, Copy, Default)]
struct Level {
    /// Its sign, and the number of the first paragraph; without a sign it is no list.
    marker: Option<Option<(Marker, u32)>>,
    bold: Option<bool>,
    italic: Option<bool>,
    is_mono: Option<bool>,
}

impl Level {
    fn of(element: &Element) -> Self {
        let letters = element.child("defRPr");
        let marker = element.children().find_map(|child| match child.local() {
            "buNone" => Some(None),
            "buChar" | "buBlip" => Some(Some((Marker::Dot, 1))),
            "buAutoNum" => {
                let kind = child.get("type").unwrap_or_default();
                let marker = match kind {
                    _ if kind.starts_with("alphaLc") => Marker::SmallLetter,
                    _ if kind.starts_with("alphaUc") => Marker::LargeLetter,
                    _ if kind.starts_with("romanLc") => Marker::SmallRoman,
                    _ if kind.starts_with("romanUc") => Marker::LargeRoman,
                    _ => Marker::Number,
                };
                Some(Some((marker, child.get("startAt").and_then(|first| first.parse().ok()).unwrap_or(1))))
            }
            _ => None,
        });
        Self { marker, ..Self::letters(letters) }
    }

    fn letters(about: Option<&Element>) -> Self {
        let told = |name: &str| about.and_then(|about| about.get(name)).map(is_on);
        let font = about.and_then(|about| about.child("latin")).and_then(|font| font.get("typeface"));
        Self { marker: None, bold: told("b"), italic: told("i"), is_mono: font.map(is_mono) }
    }

    /// What this one says, and where it says nothing, the other.
    fn or(self, other: Self) -> Self {
        Self {
            marker: self.marker.or(other.marker),
            bold: self.bold.or(other.bold),
            italic: self.italic.or(other.italic),
            is_mono: self.is_mono.or(other.is_mono),
        }
    }
}

type Levels = [Level; 9];

fn levels(element: Option<&Element>) -> Levels {
    std::array::from_fn(|at| {
        element.and_then(|element| element.child(&format!("lvl{}pPr", at + 1))).map(Level::of).unwrap_or_default()
    })
}

fn is_on(value: &str) -> bool {
    value == "1" || value == "true"
}

/// A place that a layout or a master keeps for something.
struct Holder {
    kind: String,
    number: Option<String>,
    area: Option<Area>,
    levels: Levels,
}

impl Holder {
    /// What a slide calls the place, or none if it is a thing of its own.
    fn of(shape: &Element) -> Option<Self> {
        let place = shape.children().find(|child| child.local().starts_with("nv"))?.child("nvPr")?.child("ph")?;
        Some(Self {
            kind: place.get("type").unwrap_or("obj").to_owned(),
            number: place.get("idx").map(str::to_owned),
            area: area_of(shape),
            levels: levels(shape.child("txBody").and_then(|text| text.child("lstStyle"))),
        })
    }

    fn is_title(&self) -> bool {
        ["title", "ctrTitle"].contains(&self.kind.as_str())
    }

    /// The kind of place that a master keeps for it.
    fn basic(&self) -> &str {
        match self.kind.as_str() {
            "title" | "ctrTitle" => "title",
            kind @ ("dt" | "ftr" | "sldNum" | "hdr") => kind,
            _ => "body",
        }
    }
}

/// A layout or a master.
#[derive(Default)]
struct Sheet {
    kind: String,
    holders: Vec<Holder>,
    /// For titles, for the text below them, and for all else.
    texts: [Levels; 3],
    /// What it is made of itself.
    base: Option<Rc<Self>>,
}

/// Where something stands on its slide or in its group.
fn area_of(shape: &Element) -> Option<Area> {
    let about = shape.child("spPr").or(shape.child("grpSpPr")).and_then(|about| about.child("xfrm")).or(shape.child("xfrm"))?;
    let side = |child: &str, name: &str| about.child(child)?.get(name)?.parse::<f64>().ok();
    let (left, top) = (side("off", "x")?, side("off", "y")?);
    Some([left, top, left + side("ext", "cx")?, top + side("ext", "cy")?])
}

struct Reader<'a> {
    parts: &'a Parts,
    sheets: HashMap<String, Rc<Sheet>>,
    /// Of texts that stand in no place of the layout.
    usual: Levels,
    /// The slides by their parts, for links from one to another.
    numbers: HashMap<String, usize>,
    ties: HashMap<String, Tie>,
    album: Album,
    document: Document,
}

/// Something on a slide, and where it stands.
pub type Thing = (Option<Area>, Vec<Block>);

/// How far the paragraphs of a text have counted, for each of their levels.
#[derive(Default)]
pub struct Counts([Option<(Marker, u32)>; 9]);

impl Counts {
    /// Where the next paragraph stands in its list, if it has a sign: that, and the number of the first one with it.
    pub fn mark(&mut self, level: usize, sign: Option<(Marker, u32)>) -> Option<Mark> {
        self.0[level + 1..].fill(None);
        let before = self.0[level].take();
        let (marker, first) = sign?;
        let before = before.filter(|(before, _)| *before == marker && marker != Marker::Dot);
        let number = before.map_or(first, |(_, number)| number.saturating_add(1));
        self.0[level] = Some((marker, number));
        Some(Mark { list: 0, level, marker, number, is_done: None })
    }
}

pub fn read(bytes: Vec<u8>) -> Result<Document> {
    let parts = Parts::open(bytes)?;
    let main = parts.main("ppt/presentation.xml")?;
    let show = parts.element(&main)?;
    let ties = by_id(parts.ties(&main)?);
    let slides: Vec<String> = show
        .child("sldIdLst")
        .into_iter()
        .flat_map(Element::children)
        .filter_map(|slide| ties.get(relation(slide)?))
        .map(|tie| tie.target.clone())
        .filter(|name| parts.has(name))
        .collect();
    let mut reader = Reader {
        parts: &parts,
        sheets: HashMap::new(),
        usual: levels(show.child("defaultTextStyle")),
        numbers: slides.iter().enumerate().map(|(at, name)| (name.clone(), at + 1)).collect(),
        ties: HashMap::new(),
        album: Album::default(),
        document: Document::default(),
    };
    [reader.document.title, reader.document.author, reader.document.language] = parts.about();
    for name in &slides {
        reader.slide(name)?;
    }
    reader.document.settle();
    Ok(reader.document)
}

fn by_id(ties: Vec<Tie>) -> HashMap<String, Tie> {
    ties.into_iter().map(|tie| (tie.id.clone(), tie)).collect()
}

/// The tie of an element: `r:id` beside an `id` that only counts.
fn relation(element: &Element) -> Option<&str> {
    element.attributes.iter().find(|(name, _)| name.ends_with(":id")).map(|(_, value)| value.as_str())
}

impl Reader<'_> {
    fn sheet(&mut self, name: &str) -> Result<Rc<Sheet>> {
        if let Some(known) = self.sheets.get(name) {
            return Ok(known.clone());
        }
        // One that is made of itself is a mistake of the file.
        self.sheets.insert(name.to_owned(), Rc::default());
        let element = self.parts.element(name)?;
        let base = self.parts.ties(name)?.into_iter().find(|tie| tie.kind == "slideMaster" && self.parts.has(&tie.target));
        let base = base.map(|tie| self.sheet(&tie.target)).transpose()?;
        let shapes = element.child("cSld").and_then(|slide| slide.child("spTree"));
        let texts = element.child("txStyles");
        let sheet = Rc::new(Sheet {
            kind: element.get("type").unwrap_or_default().to_owned(),
            holders: shapes.into_iter().flat_map(Element::children).filter_map(Holder::of).collect(),
            texts: ["titleStyle", "bodyStyle", "otherStyle"].map(|name| levels(texts.and_then(|texts| texts.child(name)))),
            base,
        });
        self.sheets.insert(name.to_owned(), sheet.clone());
        Ok(sheet)
    }

    fn slide(&mut self, name: &str) -> Result<()> {
        let slide = self.parts.element(name)?;
        if slide.get("show").is_some_and(|value| !is_on(value)) {
            self.document.lose(HIDDEN);
            return Ok(());
        }
        let ties = self.parts.ties(name)?;
        let part =
            |kind: &str| ties.iter().find(|tie| tie.kind == kind && self.parts.has(&tie.target)).map(|tie| tie.target.clone());
        let (layout, notes) = (part("slideLayout"), part("notesSlide"));
        if part("comments").is_some() {
            self.document.lose(COMMENTS);
        }
        self.ties = by_id(ties);
        let layout = layout.map(|name| self.sheet(&name)).transpose()?.unwrap_or_default();
        let (mut title, mut things) = (Words::new(), Vec::new());
        if let Some(tree) = slide.child("cSld").and_then(|slide| slide.child("spTree")) {
            self.things(tree, &layout, Some(&mut title), &mut things);
        }
        let mut blocks = in_order(things);
        if let Some(notes) = notes {
            let noted = self.notes(&notes)?;
            if !noted.is_empty() {
                self.document.lose(NOTES);
                blocks.push(Block::Quote(noted));
            }
        }
        if title.is_empty() && blocks.is_empty() {
            return Ok(());
        }
        let spot = Piece { what: What::Name(spot(self.numbers[name]).into()), style: Style::default(), link: None };
        let level = if ["title", "secHead"].contains(&layout.kind.as_str()) { 1 } else { 2 };
        put_slide(&mut self.document, title, level, vec![spot], blocks);
        Ok(())
    }

    fn notes(&mut self, name: &str) -> Result<Vec<Block>> {
        let notes = self.parts.element(name)?;
        let ties = std::mem::replace(&mut self.ties, by_id(self.parts.ties(name)?));
        let shapes = notes.child("cSld").and_then(|slide| slide.child("spTree")).into_iter().flat_map(Element::children);
        let mut blocks = Vec::new();
        for shape in shapes.filter(|shape| Holder::of(shape).is_some_and(|place| place.kind == "body")) {
            blocks.extend(shape.child("txBody").map(|text| self.text(text, &[self.usual])).unwrap_or_default());
        }
        self.ties = ties;
        Ok(blocks)
    }

    /// All that is on a slide or in a group. Only the first title of a slide is its title.
    fn things(&mut self, tree: &Element, layout: &Sheet, mut title: Option<&mut Words>, out: &mut Vec<Thing>) {
        for shape in tree.children() {
            let mut area = area_of(shape);
            let blocks = match shape.local() {
                "sp" => {
                    let place = Holder::of(shape);
                    let near = place.as_ref().map(|place| layout.near(place)).unwrap_or_default();
                    area = area.or_else(|| near.iter().find_map(|holder| holder.area));
                    let is_edge = place.as_ref().is_some_and(|place| ["dt", "ftr", "sldNum", "hdr"].contains(&place.basic()));
                    let Some(text) = shape.child("txBody").filter(|text| has_words(text)) else {
                        if place.is_none() {
                            self.document.lose(DRAWINGS);
                        }
                        continue;
                    };
                    if is_edge {
                        self.document.lose(EDGES);
                        continue;
                    }
                    let own = levels(text.child("lstStyle"));
                    if let Some(title) =
                        title.as_deref_mut().filter(|title| title.is_empty() && place.as_ref().is_some_and(Holder::is_title))
                    {
                        *title = self.title(text);
                        continue;
                    }
                    let mut chain = vec![own];
                    chain.extend(near.iter().map(|holder| holder.levels));
                    chain.push(match &place {
                        Some(place) => layout.texts(place),
                        None => self.usual,
                    });
                    let mut blocks = self.text(text, &chain);
                    if let Some(address) = self.address(about(shape).and_then(|about| about.child("hlinkClick"))) {
                        super::each_mut(&mut blocks, &mut |block| {
                            block
                                .words_mut()
                                .into_iter()
                                .flatten()
                                .for_each(|piece| _ = piece.link.get_or_insert(address.clone()));
                        });
                    }
                    blocks
                }
                "grpSp" => {
                    let mut inner = Vec::new();
                    self.things(shape, layout, title.as_deref_mut(), &mut inner);
                    in_order(inner)
                }
                "pic" => self.picture(shape),
                "graphicFrame" => self.frame(shape),
                "AlternateContent" => {
                    let chosen = shape
                        .child("Choice")
                        .filter(|choice| choice.children().any(|child| child.is("sp") || child.is("graphicFrame")));
                    if let Some(chosen) = chosen.or(shape.child("Fallback")) {
                        self.things(chosen, layout, title.as_deref_mut(), out);
                    }
                    continue;
                }
                "cxnSp" | "contentPart" => {
                    self.document.lose(DRAWINGS);
                    continue;
                }
                _ => continue,
            };
            if !blocks.is_empty() {
                out.push((area, blocks));
            }
        }
    }

    fn title(&mut self, text: &Element) -> Words {
        let mut words = Words::new();
        for paragraph in text.children().filter(|child| child.is("p")) {
            if !words.is_empty() {
                words.push(Piece { what: What::Break, style: Style::default(), link: None });
            }
            self.runs(paragraph, Level::default(), &mut words);
        }
        // The letters of a heading are bold by themselves.
        words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, false));
        indented(words)
    }

    /// The paragraphs of a text. What the first of `chain` does not say, the next ones do.
    fn text(&mut self, text: &Element, chain: &[Levels]) -> Vec<Block> {
        let (mut lines, mut counts) = (Vec::new(), Counts::default());
        for paragraph in text.children().filter(|child| child.is("p")) {
            let about = paragraph.child("pPr");
            let at: usize = about.and_then(|about| about.get("lvl")).and_then(|level| level.parse().ok()).unwrap_or(0).min(8);
            let own = about.map(Level::of).unwrap_or_default();
            let level = chain.iter().fold(own, |level, levels| level.or(levels[at]));
            let mut words = Words::new();
            self.runs(paragraph, Level { marker: None, ..level }, &mut words);
            let words = indented(words);
            if words.is_empty() {
                continue;
            }
            let mark = counts.mark(at, level.marker.flatten());
            let align = match about.and_then(|about| about.get("algn")) {
                Some("ctr") => Align::Middle,
                Some("r") => Align::Right,
                _ => Align::Usual,
            };
            lines.push(Line { mark, ..Line::of(Block::Paragraph { words, align }) });
        }
        stacked(lines)
    }

    fn runs(&mut self, element: &Element, level: Level, out: &mut Words) {
        for child in element.children() {
            let about = child.child("rPr");
            match child.local() {
                "r" | "fld" => {
                    let text = child.child("t").map(Element::text).unwrap_or_default();
                    let own = Level::letters(about).or(level);
                    let link = self.address(about.and_then(|about| about.child("hlinkClick")));
                    let mut style = Style::default();
                    let is_told =
                        |name: &str, none: &str| about.and_then(|about| about.get(name)).is_some_and(|value| value != none);
                    let raised: i32 =
                        about.and_then(|about| about.get("baseline")).and_then(|part| part.parse().ok()).unwrap_or(0);
                    for (kind, is_on) in [
                        (Style::BOLD, own.bold == Some(true)),
                        (Style::ITALIC, own.italic == Some(true)),
                        (Style::CODE, own.is_mono == Some(true)),
                        (Style::UNDER, link.is_none() && is_told("u", "none")),
                        (Style::STRUCK, is_told("strike", "noStrike")),
                        (Style::MARKED, about.is_some_and(|about| about.child("highlight").is_some())),
                        (Style::RAISED, raised > 0),
                        (Style::LOWERED, raised < 0),
                    ] {
                        style.set(kind, is_on);
                    }
                    // Old files have the end of a line in the text itself.
                    for (at, line) in text.split(['\u{b}', '\n']).enumerate() {
                        if at > 0 {
                            out.push(Piece { what: What::Break, style, link: link.clone() });
                        }
                        out.push(Piece { link: link.clone(), ..Piece::text(line, style) });
                    }
                }
                "br" => out.push(Piece { what: What::Break, style: Style::default(), link: None }),
                "m" | "oMath" | "oMathPara" => {
                    self.document.lose(FORMULAS);
                    out.push(Piece::text(formula(child), Style::default()));
                }
                "AlternateContent" => {
                    if let Some(chosen) = child.child("Choice").or(child.child("Fallback")) {
                        self.runs(chosen, level, out);
                    }
                }
                _ => {}
            }
        }
    }

    /// Where a link leads: out of the file, or to another slide.
    fn address(&self, link: Option<&Element>) -> Option<Rc<str>> {
        let tie = self.ties.get(relation(link?)?)?;
        if tie.is_outside {
            return Some(tie.target.as_str().into());
        }
        self.numbers.get(&tie.target).map(|&number| format!("#{}", spot(number)).into())
    }

    fn picture(&mut self, shape: &Element) -> Vec<Block> {
        let about = about(shape);
        let link = self.address(about.and_then(|about| about.child("hlinkClick")));
        let is_film = shape.find("videoFile").or(shape.find("quickTimeFile")).is_some();
        if is_film || shape.find("audioFile").or(shape.find("wavAudioFile")).is_some() {
            self.document.lose(DRAWINGS);
            if !is_film {
                // Only the sign of a loudspeaker.
                return Vec::new();
            }
        }
        let Some(fill) = shape.child("blipFill") else { return Vec::new() };
        if fill.child("srcRect").is_some_and(|cut| cut.attributes.iter().any(|(_, side)| side != "0")) {
            self.document.lose(CUT);
        }
        let blip = fill.child("blip");
        let ids = [
            fill.find("svgBlip").and_then(|drawing| drawing.get("embed")),
            blip.and_then(|blip| blip.get("embed")),
            blip.and_then(|blip| blip.get("link")),
        ];
        let words = about.and_then(|about| about.get("descr")).unwrap_or_default();
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        for tie in ids.into_iter().flatten().filter_map(|id| self.ties.get(id)) {
            let source = if tie.is_outside {
                Some(Source::Address(tie.target.as_str().into()))
            } else {
                self.album.place(self.parts, &tie.target, &mut self.document).map(Source::Inside)
            };
            if let Some(source) = source {
                let shown = Shown { source, words, size: (None, None) };
                return vec![Block::paragraph(vec![Piece { what: What::Picture(shown), style: Style::default(), link }])];
            }
        }
        self.document.lose(STRANGE);
        Vec::new()
    }

    /// A table, a chart, a diagram or something of another program.
    fn frame(&mut self, shape: &Element) -> Vec<Block> {
        let Some(data) = shape.child("graphic").and_then(|graphic| graphic.child("graphicData")) else { return Vec::new() };
        if let Some(table) = data.child("tbl") {
            return self.table(table);
        }
        let part = |id: Option<&str>| id.and_then(|id| self.ties.get(id)).and_then(|tie| self.parts.element(&tie.target).ok());
        let blocks = if data.get("uri").is_some_and(|uri| uri.ends_with("/chart")) {
            part(data.child("chart").and_then(relation)).map(|chart| figure::chart(&chart)).unwrap_or_default()
        } else if let Some(diagram) = data.child("relIds") {
            part(diagram.get("dm")).and_then(|diagram| figure::diagram(&diagram)).into_iter().collect()
        } else if let Some(picture) = data.find("pic") {
            return self.picture(picture);
        } else {
            Vec::new()
        };
        self.document.lose(if blocks.is_empty() { DRAWINGS } else { FIGURES });
        blocks
    }

    fn table(&mut self, element: &Element) -> Vec<Block> {
        let has_heads = element.child("tblPr").and_then(|about| about.get("firstRow")).is_some_and(is_on);
        let mut table = Table { heads: usize::from(has_heads), ..Table::default() };
        let count = |cell: &Element, name: &str| cell.get(name).and_then(|count| count.parse().ok()).unwrap_or(1).clamp(1, 1000);
        for row in element.children().filter(|child| child.is("tr")) {
            let is_joined = |cell: &Element| ["hMerge", "vMerge"].iter().any(|name| cell.get(name).is_some_and(is_on));
            let mut fields = Vec::new();
            for cell in row.children().filter(|child| child.is("tc") && !is_joined(child)) {
                let blocks = cell.child("txBody").map(|text| self.text(text, &[self.usual])).unwrap_or_default();
                fields.push(Field { across: count(cell, "gridSpan"), down: count(cell, "rowSpan"), ..field_of(blocks) });
            }
            table.rows.push(fields);
        }
        settle_heads(&mut table);
        if let Some(blocks) = unframed(&mut table) {
            return blocks;
        }
        if table.rows.iter().flatten().all(|field| field.blocks.is_empty()) { Vec::new() } else { vec![Block::Table(table)] }
    }
}

impl Sheet {
    /// The places it and what it is made of keep for this one, the nearest first.
    fn near(&self, place: &Holder) -> Vec<&Holder> {
        let same = |one: &&Holder| one.number.is_some() && one.number == place.number;
        let like = |one: &&Holder| one.kind == place.kind || one.is_title() && place.is_title();
        let own = self.holders.iter().find(same).filter(|one| one.basic() == place.basic());
        let own = own.or_else(|| self.holders.iter().find(like));
        let base = self.base.as_ref().and_then(|base| base.holders.iter().find(|one| one.basic() == place.basic()));
        own.into_iter().chain(base).collect()
    }

    fn texts(&self, place: &Holder) -> Levels {
        let master = self.base.as_deref().unwrap_or(self);
        master.texts[match place.basic() {
            "title" => 0,
            "body" => 1,
            _ => 2,
        }]
    }
}

/// What the file says of a thing: its name, its words for those who cannot see it, and its link.
fn about(shape: &Element) -> Option<&Element> {
    shape.children().find(|child| child.local().starts_with("nv"))?.child("cNvPr")
}

fn has_words(text: &Element) -> bool {
    text.children()
        .filter(|child| child.is("p"))
        .any(|paragraph| paragraph.children().any(|child| !["pPr", "endParaRPr"].contains(&child.local())))
}

/// The name of a slide for the links that lead to it.
pub fn spot(number: usize) -> String {
    format!("slide-{number}")
}

pub fn in_order(things: Vec<Thing>) -> Vec<Block> {
    let (areas, mut blocks): (Vec<_>, Vec<_>) = things.into_iter().map(|(area, blocks)| (area, Some(blocks))).unzip();
    order::read(&areas).into_iter().filter_map(|at| blocks[at].take()).flatten().collect()
}

/// Puts a slide behind those before it: below its title, or below a line if it has none.
pub fn put_slide(document: &mut Document, title: Words, level: u8, spots: Words, mut blocks: Vec<Block>) {
    // On which side the words of a slide stand is a matter of its look.
    super::each_mut(&mut blocks, &mut |block| {
        if let Block::Paragraph { align, .. } = block {
            *align = Align::Usual;
        }
    });
    if title.is_empty() {
        if !document.blocks.is_empty() {
            document.blocks.push(Block::Rule);
        }
        match blocks.first_mut() {
            Some(Block::Paragraph { words, .. }) => drop(words.splice(..0, spots)),
            _ => blocks.insert(0, Block::paragraph(spots)),
        }
    } else {
        let words = spots.into_iter().chain(title).collect();
        document.blocks.push(Block::Heading { level, words, align: Align::Usual });
    }
    document.blocks.append(&mut blocks);
}
