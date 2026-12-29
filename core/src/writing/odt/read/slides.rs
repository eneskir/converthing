//! Presentations of LibreOffice and its relatives: what the slides say, in the order in which they are read.

use std::collections::HashSet;

use super::super::super::lines::{Line, stacked};
use super::super::super::slides::order::Area;
use super::super::super::slides::{Counts, DRAWINGS, EDGES, FIGURES, HIDDEN, NOTES, Thing, in_order, put_slide, spot};
use super::super::super::{Align, Block, Document, Piece, Style, What, Words, each, indented};
use super::{Marker, Reader, length, opened};
use crate::error::Result;
use crate::parts::{Parts, resolved};
use crate::xml::Element;

pub fn read_slides(bytes: Vec<u8>) -> Result<Document> {
    let parts = Parts::open(bytes)?;
    let (mut reader, content, styles) = opened(&parts)?;
    reader.is_shown = true;
    let is_hidden =
        |style: &&Element| style.child("drawing-page-properties").and_then(|page| page.get("visibility")) == Some("hidden");
    let all = [&content, &styles].into_iter().flat_map(Element::children).filter(|child| child.local().ends_with("styles"));
    let hidden: HashSet<&str> = all.flat_map(Element::children).filter(is_hidden).filter_map(|style| style.get("name")).collect();
    let pages = content.find("presentation").into_iter().flat_map(Element::children).filter(|child| child.is("page"));
    for (at, page) in pages.enumerate() {
        if page.get("style-name").is_some_and(|style| hidden.contains(style)) {
            reader.document.lose(HIDDEN);
        } else {
            reader.slide(page, at + 1);
        }
    }
    reader.done()
}

fn class(element: &Element) -> &str {
    element.get("class").unwrap_or_default()
}

fn area_of(element: &Element) -> Option<Area> {
    let side = |name: &str| element.get(name).and_then(length);
    let (left, top) = (side("x")?, side("y")?);
    Some([left, top, left + side("width")?, top + side("height").or(side("min-height"))?])
}

impl Reader<'_> {
    fn slide(&mut self, page: &Element, number: usize) {
        let (mut title, mut things) = (Words::new(), Vec::new());
        self.things(page, &mut title, &mut things);
        let mut blocks = in_order(things);
        let mut noted = Vec::new();
        for frame in page.child("notes").into_iter().flat_map(Element::children).filter(|frame| class(frame) == "notes") {
            noted.extend(frame.child("text-box").map(|text| self.told(text)).unwrap_or_default());
        }
        if !noted.is_empty() {
            self.document.lose(NOTES);
            blocks.push(Block::Quote(noted));
        }
        if title.is_empty() && blocks.is_empty() {
            return;
        }
        let own = spot(number);
        let names = [own.as_str(), page.get("name").unwrap_or(&own)];
        let place = |name: &str| Piece { what: What::Name(name.into()), style: Style::default(), link: None };
        let level = if page.children().any(|child| class(child) == "subtitle") { 1 } else { 2 };
        put_slide(&mut self.document, title, level, names.map(place).to_vec(), blocks);
    }

    fn things(&mut self, element: &Element, title: &mut Words, out: &mut Vec<Thing>) {
        for child in element.children() {
            let blocks = match child.local() {
                _ if child.get("placeholder") == Some("true") => continue,
                _ if ["header", "footer", "date-time", "page-number"].contains(&class(child)) => {
                    self.document.lose(EDGES);
                    continue;
                }
                "frame" if class(child) == "title" && title.is_empty() => {
                    *title = child.child("text-box").map(|text| self.title(text)).unwrap_or_default();
                    continue;
                }
                "frame" => self.held(child),
                "g" => {
                    let mut inner = Vec::new();
                    self.things(child, title, &mut inner);
                    in_order(inner)
                }
                "a" => {
                    self.things(child, title, out);
                    continue;
                }
                "custom-shape" | "rect" | "ellipse" | "circle" | "path" | "polygon" | "polyline" | "line" | "connector"
                | "caption" => {
                    let blocks = self.told(child);
                    if blocks.is_empty() {
                        self.document.lose(DRAWINGS);
                    }
                    blocks
                }
                _ => continue,
            };
            if !blocks.is_empty() {
                out.push((area_of(child), blocks));
            }
        }
    }

    /// What is in a frame: a text, a table, a chart or a picture.
    fn held(&mut self, frame: &Element) -> Vec<Block> {
        if let Some(text) = frame.child("text-box") {
            return self.told(text);
        }
        let mut lines = Vec::new();
        if let Some(table) = frame.child("table") {
            self.table(table, &mut lines);
            return stacked(lines);
        }
        if let Some(address) = frame.child("object").and_then(|object| object.get("href")) {
            let part = format!("{}/content.xml", resolved("", address));
            let chart = Some(part).filter(|part| self.parts.has(part)).and_then(|part| self.parts.element(&part).ok());
            if let Some(table) = chart.as_ref().and_then(|content| content.find("chart")).and_then(|chart| chart.find("table")) {
                self.table(table, &mut lines);
            }
            for line in &mut lines {
                // The first column names the points, the others are their numbers.
                if let Block::Table(table) = &mut line.block {
                    table.rows.iter_mut().flat_map(|row| row.iter_mut().skip(1)).for_each(|field| field.align = Align::Right);
                }
            }
            if !lines.is_empty() {
                self.document.lose(FIGURES);
                return stacked(lines);
            }
        }
        if frame.child("plugin").is_some() {
            self.document.lose(DRAWINGS);
            if frame.child("image").is_none() {
                return Vec::new();
            }
        }
        let mut words = Words::new();
        self.frame(frame, Style::default(), None, &mut words);
        words.iter_mut().for_each(|piece| {
            // How large it is on the slide says nothing about it in a text.
            if let What::Picture(shown) = &mut piece.what {
                shown.size = (None, None);
            }
        });
        if words.is_empty() { Vec::new() } else { vec![Block::paragraph(words)] }
    }

    fn title(&mut self, text: &Element) -> Words {
        let mut words = Words::new();
        each(&self.told(text), &mut |block| {
            if !words.is_empty() && !block.words().is_empty() {
                words.push(Piece { what: What::Break, style: Style::default(), link: None });
            }
            words.extend(block.words().iter().cloned());
        });
        words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, false));
        indented(words)
    }

    pub(super) fn told(&mut self, text: &Element) -> Vec<Block> {
        let (mut lines, mut counts) = (Vec::new(), Counts::default());
        self.flat(text, None, &mut counts, &mut lines);
        stacked(lines)
    }

    /// Each paragraph of a slide can have a list of its own around it, as deep as it is set in. `list` is the style of
    /// the list around it and its depth, counted from 1.
    fn flat(&mut self, element: &Element, list: Option<(&str, usize)>, counts: &mut Counts, out: &mut Vec<Line>) {
        const DEEPEST: usize = 9;
        let mut is_first = element.is("list-item");
        for child in element.children() {
            match child.local() {
                "p" | "h" => {
                    let from = out.len();
                    self.paragraph(child, out);
                    if out.len() == from {
                        continue;
                    }
                    let (style, depth) = list.unwrap_or(("", 1));
                    // A list whose style says nothing of this depth has no signs there.
                    let sign = if self.lists.contains_key(style) { "" } else { "•" };
                    let known = self.lists.get(style).and_then(|levels| levels.get(&depth)).cloned();
                    let (marker, first, sign) = known.unwrap_or((Marker::Dot, 1, sign.into()));
                    let first = element.get("start-value").and_then(|first| first.parse().ok()).unwrap_or(first);
                    let has_sign = is_first && (marker != Marker::Dot || !sign.trim().is_empty());
                    out[from].mark = counts.mark(depth - 1, has_sign.then_some((marker, first)));
                    is_first = false;
                }
                "list" => {
                    let style = child.get("style-name").or(list.map(|(style, _)| style)).unwrap_or_default();
                    let depth = (list.map_or(0, |(_, depth)| depth) + 1).min(DEEPEST);
                    for item in child.children().filter(|item| item.is("list-item") || item.is("list-header")) {
                        self.flat(item, Some((style, depth)), counts, out);
                    }
                }
                _ => {}
            }
        }
    }
}
