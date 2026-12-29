//! Labels that are pieces of a web page inside a drawing, as programs for diagrams write them.

use std::collections::HashMap;
use std::rc::Rc;

use super::shape::{Room, Side};
use super::style::{Anchor, Paint, Style, Tree};
use super::words::{Fonts, Letter, Loose, placed};
use crate::xml::{Element, Node};

/// The letters of the page in `element`, and whether these are all that it shows.
pub fn on_page(tree: &Tree, fonts: &mut Fonts, element: &Element, style: &Style, room: &Room) -> (Vec<Letter>, bool) {
    let length = |name: &str, side: Side| tree.get(element, name).and_then(|text| room.length(text, side)).unwrap_or(0.0);
    let (left, top) = (length("x", Side::Across), length("y", Side::Down));
    let (width, height) = (length("width", Side::Across), length("height", Side::Down));
    let first = Style { stroke: Paint::None, ..style.clone() };
    let mut page =
        Page { tree, room: Room { width, height, ..*room }, lines: vec![Row::default()], is_whole: true, is_in_middle: false };
    page.read(element, &first, Way { align: Anchor::Start, may_fold: true, high: None }, 0);
    let Page { lines, is_whole, is_in_middle, .. } = page;
    let mut rows = Vec::new();
    for line in lines {
        fold(tree, fonts, line, width, &mut rows);
    }
    rows.retain(|row| !row.letters.is_empty());
    let largest = |row: &Row| row.letters.iter().map(|(_, style)| style.size).fold(0.0, f64::max);
    let reach = |row: &Row| {
        let face = fonts.of_style(&tree.fonts, &row.letters[0].1).first().copied();
        face.map_or((0.9, -0.2), |face| fonts.faces[face].font.reach())
    };
    let reaches: Vec<(f64, f64)> = rows.iter().map(reach).collect();
    // Where nothing is told, a line is as high as its font.
    for (row, (above, below)) in rows.iter_mut().zip(&reaches).filter(|(row, _)| row.high == 0.0) {
        row.high = (above - below) * largest(row);
    }
    let whole: f64 = rows.iter().map(|row| row.high).sum();
    let mut y = top + if is_in_middle { (height - whole) / 2.0 } else { 0.0 };
    let mut out = Vec::new();
    for (row, (above, below)) in rows.into_iter().zip(reaches) {
        let largest = largest(&row);
        let Row { letters, align, high } = row;
        let is_turned = letters[0].1.is_turned;
        let start = match align {
            Anchor::Start => left,
            Anchor::Middle => left + width / 2.0,
            Anchor::End => left + width,
        };
        let foot = y + (high - (above - below) * largest) / 2.0 + above * largest;
        y += high;
        let loose: Vec<Loose> = letters
            .into_iter()
            .enumerate()
            .map(|(at, (letter, style))| {
                let is_first = at == 0;
                Loose { x: is_first.then_some(start), y: is_first.then_some(foot), ..Loose::new(letter, style) }
            })
            .collect();
        out.extend(placed(tree, fonts, &loose, &[], Vec::new(), is_turned));
    }
    (out, is_whole)
}

struct Row {
    letters: Vec<(char, Rc<Style>)>,
    align: Anchor,
    /// 0 where nothing is told.
    high: f64,
}

impl Default for Row {
    fn default() -> Self {
        Self { letters: Vec::new(), align: Anchor::Start, high: 0.0 }
    }
}

/// How the lines of a piece of the page lie.
#[derive(Clone, Copy)]
struct Way {
    align: Anchor,
    may_fold: bool,
    /// In parts of the size of the letters, where it is told.
    high: Option<f64>,
}

struct Page<'t, 'a> {
    tree: &'t Tree<'a>,
    room: Room,
    lines: Vec<Row>,
    is_whole: bool,
    /// Whether the text stands in the middle of the box.
    is_in_middle: bool,
}

impl Page<'_, '_> {
    fn read(&mut self, element: &Element, around: &Style, way: Way, depth: usize) {
        const DEEPEST: usize = 64;
        let own = Rc::new(Style { anchor: way.align, ..around.clone() });
        for node in &element.nodes {
            match node {
                Node::Text(text) => self.text(text, &own, way),
                Node::Element(child) if depth < DEEPEST => self.element(child, around, way, depth),
                Node::Element(_) => {}
            }
        }
    }

    fn element(&mut self, element: &Element, around: &Style, way: Way, depth: usize) {
        const IN_LINES: [&str; 14] =
            ["span", "b", "strong", "i", "em", "u", "a", "font", "sub", "sup", "code", "small", "label", "foreignObject"];
        let tree = self.tree;
        if tree.get(element, "display") == Some("none") {
            return;
        }
        let mut style = around.of(tree, element, &self.room);
        let mut align = way.align;
        match element.local() {
            "style" | "script" | "title" | "head" => return,
            "br" => return self.lines.push(Row::default()),
            "b" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "th" => style.weight = style.weight.max(700),
            "i" | "em" => style.is_slanted = true,
            "center" => align = Anchor::Middle,
            "img" | "svg" | "table" | "canvas" | "video" | "input" | "math" => self.is_whole = false,
            _ => {}
        }
        style.fill = Paint::Tone(style.tone);
        match tree.get(element, "text-align").or(element.get("align")) {
            Some("center") => align = Anchor::Middle,
            Some("right" | "end") => align = Anchor::End,
            Some("left" | "start" | "justify") => align = Anchor::Start,
            _ => {}
        }
        self.is_in_middle |= tree.get(element, "align-items").is_some_and(|told| told.contains("center"));
        let may_fold = match tree.get(element, "white-space") {
            Some("nowrap" | "pre") => false,
            Some(_) => true,
            None => way.may_fold,
        };
        let told = tree.get(element, "line-height");
        let high = told.and_then(|text| {
            let whole = Room { width: style.size, height: style.size, letters: style.size, ..self.room };
            let times: Option<f64> = text.trim().parse().ok();
            times.or_else(|| whole.length(text, Side::Across).map(|length| length / style.size.max(0.1)))
        });
        let high = if told == Some("normal") { None } else { high.filter(|high| *high > 0.0).or(way.high) };
        let way = Way { align, may_fold, high };
        let is_block = !IN_LINES.contains(&element.local());
        if is_block {
            self.end_line();
        }
        self.read(element, &style, way, depth + 1);
        if is_block {
            self.end_line();
        }
    }

    fn end_line(&mut self) {
        if self.lines.last().is_some_and(|line| !line.letters.is_empty()) {
            self.lines.push(Row::default());
        }
    }

    fn text(&mut self, text: &str, style: &Rc<Style>, way: Way) {
        for letter in text.chars() {
            if style.keeps_blanks && letter == '\n' {
                self.lines.push(Row::default());
                continue;
            }
            let Some(line) = self.lines.last_mut() else { return };
            let is_blank = matches!(letter, ' ' | '\t' | '\n' | '\r');
            let is_after_blank = line.letters.last().is_none_or(|(last, _)| matches!(last, ' ' | '\u{A0}'));
            if is_blank && !style.keeps_blanks && is_after_blank {
                continue;
            }
            line.align = way.align;
            line.high = line.high.max(way.high.unwrap_or(0.0) * style.size);
            // Where no line may end, a blank does not part words.
            let letter = if !is_blank {
                letter
            } else if way.may_fold {
                ' '
            } else {
                '\u{A0}'
            };
            line.letters.push((letter, Rc::clone(style)));
        }
    }
}

/// Breaks a line at its blanks where it is longer than the box.
fn fold(tree: &Tree, fonts: &mut Fonts, line: Row, width: f64, rows: &mut Vec<Row>) {
    /// The box was measured by another program, perhaps with another font.
    const SLACK: f64 = 1.02;
    let Row { mut letters, align, high } = line;
    while letters.last().is_some_and(|(letter, _)| matches!(letter, ' ' | '\u{A0}')) {
        letters.pop();
    }
    let mut faces: HashMap<*const Style, Vec<usize>> = HashMap::new();
    let mut row: Vec<(char, Rc<Style>)> = Vec::new();
    let (mut long, mut blank) = (0.0, None);
    for (letter, style) in letters {
        let of_style = faces.entry(Rc::as_ptr(&style)).or_insert_with(|| fonts.of_style(&tree.fonts, &style)).clone();
        long += fonts.width(&tree.fonts, &of_style, letter, &style) * style.size + style.letter_room;
        if letter == ' ' {
            blank = Some((row.len(), long));
        }
        row.push((letter, style));
        if width > 1.0
            && long > width * SLACK
            && letter != ' '
            && let Some((at, before)) = blank.take()
        {
            let rest = row.split_off(at + 1);
            row.pop();
            rows.push(Row { letters: std::mem::replace(&mut row, rest), align, high });
            long -= before;
        }
    }
    rows.push(Row { letters: row, align, high });
}
