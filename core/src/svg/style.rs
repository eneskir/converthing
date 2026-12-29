//! What an SVG file says of the look of its elements: in attributes, in style sheets, and by what surrounds them.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ptr::from_ref;
use std::rc::Rc;

use super::shape::{Room, Side, Words};
use crate::palette::{Colour, colour};
use crate::vector::{Cap, Join};
use crate::writing::bytes_of_address;
use crate::xml::Element;

/// A font that the file brings along.
pub struct Brought {
    pub family: String,
    pub weight: u16,
    pub is_slanted: bool,
    pub data: Vec<u8>,
}

/// The elements with all that is said of each.
pub struct Tree<'a> {
    pub root: &'a Element,
    ids: HashMap<&'a str, &'a Element>,
    told: HashMap<*const Element, Vec<(String, String)>>,
    pub fonts: Vec<Brought>,
    pub moves: bool,
}

impl<'a> Tree<'a> {
    pub fn new(root: &'a Element) -> Self {
        let mut sheets = String::new();
        gather(root, &mut sheets);
        let mut sheet = Sheet::default();
        sheet.read(&without_notes(&sheets), 0);
        sheet.rules.sort_by_key(|rule| rule.worth);
        let moves = sheet.moves;
        let mut tree = Self { root, ids: HashMap::new(), told: HashMap::new(), fonts: sheet.fonts, moves };
        let mut path = vec![Step { element: root, place: 0, count: 1 }];
        tree.walk(&sheet.rules, &mut path);
        tree
    }

    fn walk(&mut self, rules: &[Rule], path: &mut Vec<Step<'a>>) {
        let Some(Step { element, .. }) = path.last().copied() else { return };
        if let Some(id) = element.get("id") {
            self.ids.entry(id).or_insert(element);
        }
        self.moves |= matches!(element.local(), "animate" | "animateTransform" | "animateMotion" | "animateColor" | "set");
        let mut told = Vec::new();
        for (name, value) in &element.attributes {
            if !name.contains(':') && name != "style" {
                tell(&mut told, name, value);
            }
        }
        let mut last = Vec::new();
        for rule in rules.iter().filter(|rule| rule.suits(path)) {
            for (name, value, is_last) in rule.told.iter() {
                tell(if *is_last { &mut last } else { &mut told }, name, value);
            }
        }
        for (name, value, is_last) in
            element.get("style").map(|style| declarations(&without_notes(style))).iter().flat_map(|told| told.iter())
        {
            tell(if *is_last { &mut last } else { &mut told }, name, value);
        }
        told.extend(last);
        self.told.insert(from_ref(element), told);
        let count = element.children().count();
        for (place, child) in element.children().enumerate() {
            path.push(Step { element: child, place, count });
            self.walk(rules, path);
            path.pop();
        }
    }

    pub fn by_id(&self, id: &str) -> Option<&'a Element> {
        self.ids.get(id).copied()
    }

    /// What the element itself says, not what it takes over from others.
    pub fn get(&self, element: &Element, name: &str) -> Option<&str> {
        let told = self.told.get(&from_ref(element))?;
        told.iter().rev().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }

    /// The element that `href` leads to.
    pub fn linked(&self, element: &Element) -> Option<&'a Element> {
        self.by_id(element.get("href")?.trim().strip_prefix('#')?)
    }

    /// The element that `url(#name)` leads to.
    pub fn link(&self, value: &str) -> Option<&'a Element> {
        self.by_id(address(value)?.0.strip_prefix('#')?)
    }
}

fn gather(element: &Element, out: &mut String) {
    for child in element.children() {
        if child.is("style") {
            *out += &child.text();
            out.push('\n');
        } else {
            gather(child, out);
        }
    }
}

/// The address in `url(...)`, and what stands behind it.
pub fn address(value: &str) -> Option<(&str, &str)> {
    let value = value.trim();
    let inside = value.strip_prefix("url(")?;
    let (address, rest) = inside.split_once(')')?;
    Some((address.trim().trim_matches(['"', '\'']), rest.trim()))
}

fn tell(told: &mut Vec<(String, String)>, name: &str, value: &str) {
    let value = value.trim();
    match name {
        "marker" => {
            for name in ["marker-start", "marker-mid", "marker-end"] {
                told.push((name.to_owned(), value.to_owned()));
            }
        }
        "font" => {
            let mut parts = value.split_ascii_whitespace();
            for part in parts.by_ref() {
                let is_size = part.starts_with(|sign: char| sign.is_ascii_digit() || sign == '.');
                let name = match part {
                    "italic" | "oblique" => "font-style",
                    _ if is_size && !part.bytes().all(|sign| sign.is_ascii_digit()) => "font-size",
                    "bold" | "bolder" | "lighter" => "font-weight",
                    _ if is_size => "font-weight",
                    _ if wide_of(part).is_some() => "font-stretch",
                    _ => continue,
                };
                told.push((name.to_owned(), part.split('/').next().unwrap_or(part).to_owned()));
                if name == "font-size" {
                    let high = part.split_once('/').map_or("normal", |(_, high)| high);
                    told.push(("line-height".to_owned(), high.to_owned()));
                    break;
                }
            }
            told.push(("font-family".to_owned(), parts.collect::<Vec<_>>().join(" ")));
        }
        _ => told.push((name.to_owned(), value.to_owned())),
    }
}

fn without_notes(text: &str) -> Cow<'_, str> {
    if !text.contains("/*") {
        return Cow::Borrowed(text);
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("/*") {
        out += before;
        rest = after.split_once("*/").map_or("", |(_, after)| after);
    }
    Cow::Owned(out + rest)
}

/// `name: value` between semicolons, but not between those inside of brackets and quotes.
fn declarations(text: &str) -> Vec<(String, String, bool)> {
    let mut found = Vec::new();
    let mut tell = |part: &str| {
        let Some((name, value)) = part.split_once(':') else { return };
        let (name, value) = (name.trim(), value.trim());
        let (value, is_last) = match value.rsplit_once('!') {
            Some((value, word)) if word.trim().eq_ignore_ascii_case("important") => (value.trim(), true),
            _ => (value, false),
        };
        let name = if name.starts_with("--") { name.to_owned() } else { name.to_ascii_lowercase() };
        found.push((name, value.to_owned(), is_last));
    };
    let (mut start, mut depth, mut quote) = (0, 0_usize, None);
    for (at, sign) in text.char_indices() {
        match (quote, sign) {
            (Some(open), _) => quote = quote.filter(|_| sign != open),
            (None, '"' | '\'') => quote = Some(sign),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, ';') if depth == 0 => {
                tell(&text[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    tell(&text[start..]);
    found
}

#[derive(Clone, Copy)]
struct Step<'a> {
    element: &'a Element,
    /// Among the elements beside it, and how many these are.
    place: usize,
    count: usize,
}

#[derive(Default)]
struct Sheet {
    rules: Vec<Rule>,
    fonts: Vec<Brought>,
    moves: bool,
}

struct Rule {
    /// From the outermost element to the one meant. Whether each has to stand right inside the one before.
    parts: Vec<(Part, bool)>,
    worth: [usize; 4],
    told: Rc<Vec<(String, String, bool)>>,
}

#[derive(Default)]
struct Part {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attributes: Vec<(String, Option<String>)>,
    places: Vec<Place>,
}

enum Place {
    Root,
    /// Every so many, from this one on.
    Nth(usize, usize),
    Last,
}

impl Sheet {
    fn read(&mut self, text: &str, depth: usize) {
        const DEEPEST: usize = 8;
        let mut rest = text;
        while let Some(begin) = rest.find(['{', ';']) {
            if rest.as_bytes()[begin] == b';' {
                // Another sheet, or the letters it is written in.
                rest = &rest[begin + 1..];
                continue;
            }
            let head = rest[..begin].trim();
            let mut open = 0;
            let end = rest[begin..].char_indices().find_map(|(at, sign)| {
                open += i32::from(sign == '{') - i32::from(sign == '}');
                (open == 0).then_some(begin + at)
            });
            let end = end.unwrap_or(rest.len());
            let inside = &rest[begin + 1..end];
            rest = rest.get(end + 1..).unwrap_or("");
            if let Some(word) = head.strip_prefix('@') {
                let word = word.to_ascii_lowercase();
                if word.starts_with("font-face") {
                    self.fonts.extend(brought(inside));
                } else if word.contains("keyframes") {
                    self.moves = true;
                } else if (word.starts_with("media") && !word.contains("print") && !word.contains("dark")
                    || word.starts_with("supports")
                    || word.starts_with("layer"))
                    && depth < DEEPEST
                {
                    self.read(inside, depth + 1);
                }
                continue;
            }
            let told = Rc::new(declarations(inside));
            for one in head.split(',') {
                if let Some(parts) = selector(one) {
                    let count = |of: fn(&Part) -> usize| parts.iter().map(|(part, _)| of(part)).sum::<usize>();
                    let worth = [
                        count(|part| usize::from(part.id.is_some())),
                        count(|part| part.classes.len() + part.attributes.len() + part.places.len()),
                        count(|part| usize::from(part.tag.is_some())),
                        self.rules.len(),
                    ];
                    self.rules.push(Rule { parts, worth, told: Rc::clone(&told) });
                }
            }
        }
    }
}

fn brought(inside: &str) -> Option<Brought> {
    let told = declarations(inside);
    let get = |name: &str| told.iter().rev().find(|(known, ..)| known == name).map(|(_, value, _)| value.as_str());
    let source = get("src")?;
    let start = source.find("url(")?;
    let data = bytes_of_address(address(&source[start..])?.0)?;
    Some(Brought {
        family: get("font-family")?.trim_matches(['"', '\'']).to_owned(),
        weight: get("font-weight").and_then(weight_of).unwrap_or(400),
        is_slanted: get("font-style").is_some_and(|style| style != "normal"),
        data,
    })
}

/// Nothing if a part of it is not known: then it suits no element.
fn selector(text: &str) -> Option<Vec<(Part, bool)>> {
    let text = text.replace('>', " > ");
    let mut parts = Vec::new();
    let mut is_right_inside = false;
    for word in text.split_ascii_whitespace() {
        if word == ">" {
            is_right_inside = true;
            continue;
        }
        let mut part = Part::default();
        let mut rest = word;
        if let Some(after) = rest.strip_prefix('*') {
            rest = after;
        }
        while !rest.is_empty() {
            let sign = rest.chars().next().filter(|sign| ".#[:".contains(*sign));
            let from = usize::from(sign.is_some());
            let end = if sign == Some('[') {
                rest.find(']')? + 1
            } else {
                let mut depth = 0;
                let ends = |(at, letter): (usize, char)| {
                    depth += i32::from(letter == '(') - i32::from(letter == ')');
                    (depth == 0 && ".#[:".contains(letter)).then_some(from + at)
                };
                rest[from..].char_indices().find_map(ends).unwrap_or(rest.len())
            };
            let name = &rest[from..end];
            rest = &rest[end..];
            match sign {
                None => part.tag = Some(name.rsplit('|').next()?.to_owned()),
                Some('.') => part.classes.push(name.replace('\\', "")),
                Some('#') => part.id = Some(name.replace('\\', "")),
                Some('[') => {
                    let name = name.trim_end_matches(']');
                    let (name, value) = match name.split_once('=') {
                        Some((name, _)) if name.ends_with(['~', '|', '^', '$', '*']) => return None,
                        Some((name, value)) => (name, Some(value.trim_matches(['"', '\'']).to_owned())),
                        None => (name, None),
                    };
                    part.attributes.push((name.trim().to_owned(), value));
                }
                _ => part.places.push(match name {
                    "root" => Place::Root,
                    "first-child" => Place::Nth(0, 1),
                    "last-child" => Place::Last,
                    _ => {
                        let which = name.strip_prefix("nth-child(")?.strip_suffix(')')?.trim();
                        match which {
                            "odd" => Place::Nth(2, 1),
                            "even" => Place::Nth(2, 0),
                            _ => match which.split_once('n') {
                                Some((every, from)) => Place::Nth(
                                    every.trim().parse().ok()?,
                                    from.trim().trim_start_matches('+').trim().parse().unwrap_or(0),
                                ),
                                None => Place::Nth(0, which.parse().ok()?),
                            },
                        }
                    }
                }),
            }
        }
        parts.push((part, std::mem::take(&mut is_right_inside)));
    }
    if parts.is_empty() { None } else { Some(parts) }
}

impl Part {
    fn suits(&self, Step { element, place, count }: &Step, is_root: bool) -> bool {
        let has_class = |class: &String| {
            element.get("class").is_some_and(|classes| classes.split_ascii_whitespace().any(|known| known == class))
        };
        let stands = |wanted: &Place| match *wanted {
            Place::Root => is_root,
            Place::Last => place + 1 == *count,
            Place::Nth(0, from) => place + 1 == from,
            Place::Nth(every, from) => place + 1 >= from && (place + 1 - from).is_multiple_of(every),
        };
        self.tag.as_ref().is_none_or(|tag| element.is(tag))
            && self.id.as_ref().is_none_or(|id| element.get("id") == Some(id))
            && self.classes.iter().all(has_class)
            && self
                .attributes
                .iter()
                .all(|(name, value)| element.get(name).is_some_and(|known| value.as_ref().is_none_or(|value| value == known)))
            && self.places.iter().all(stands)
    }
}

impl Rule {
    fn suits(&self, path: &[Step]) -> bool {
        fn from(parts: &[(Part, bool)], path: &[Step], is_right_inside: bool) -> bool {
            let Some(((part, next), outer)) = parts.split_last() else { return true };
            let ends = (1..=path.len()).rev().take(if is_right_inside { 1 } else { usize::MAX });
            ends.into_iter().any(|end| part.suits(&path[end - 1], end == 1) && from(outer, &path[..end - 1], *next))
        }
        from(&self.parts, path, true)
    }
}

/// A colour and how solid it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    pub colour: Colour,
    pub alpha: f64,
}

impl Tone {
    pub const BLACK: Self = Self { colour: Colour::Rgb([0.0; 3]), alpha: 1.0 };
    pub const CLEAR: Self = Self { colour: Colour::Rgb([0.0; 3]), alpha: 0.0 };

    pub fn read(text: &str, own: Self) -> Option<Self> {
        let text = text.trim();
        let small = text.to_ascii_lowercase();
        match small.as_str() {
            "currentcolor" => return Some(own),
            "transparent" => return Some(Self::CLEAR),
            // The colours that Windows gives its windows.
            "windowtext" | "canvastext" | "buttontext" => return Some(Self::BLACK),
            "window" | "canvas" => return Some(Self { colour: Colour::Rgb([1.0; 3]), alpha: 1.0 }),
            _ => {}
        }
        // Older programs write the numbers of their print colours behind.
        let plain = small.split("icc-color(").next()?.trim();
        let (colour, is_clear) = colour(plain)?;
        let alpha = if is_clear { alpha_of(plain).unwrap_or(1.0) } else { 1.0 };
        Some(Self { colour, alpha })
    }
}

/// How solid a colour is that says it.
fn alpha_of(text: &str) -> Option<f64> {
    if let Some(digits) = text.strip_prefix('#') {
        let last = u32::from_str_radix(digits.get(digits.len() / 4 * 3..)?, 16).ok()?;
        return Some(f64::from(last) / if digits.len() == 4 { 15.0 } else { 255.0 });
    }
    let inside = text.strip_suffix(')')?;
    let part = match inside.split_once('/') {
        Some((_, part)) => part,
        None => inside.rsplit(',').next()?,
    };
    share(part)
}

/// `0.5` or `50%`, never less than nothing nor more than all.
pub fn share(text: &str) -> Option<f64> {
    let mut words = Words::new(text);
    let number = words.number()?;
    let number = if words.rest().trim() == "%" { number / 100.0 } else { number };
    Some(number.clamp(0.0, 1.0))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    None,
    Tone(Tone),
    /// The name of a gradient or a pattern, and what takes its place if there is none.
    Link(Rc<str>, Option<Tone>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

/// Where on the letters their line lies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    Foot,
    Middle,
    Central,
    Hanging,
    Top,
    Bottom,
}

/// What elements take over from those around them.
#[derive(Clone)]
pub struct Style {
    pub tone: Tone,
    pub fill: Paint,
    pub fill_opacity: f64,
    pub is_even_odd: bool,
    pub clips_even_odd: bool,
    pub stroke: Paint,
    pub stroke_opacity: f64,
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f64,
    pub dashes: Vec<f64>,
    pub dash_start: f64,
    pub is_stroke_first: bool,
    pub markers: [Option<Rc<str>>; 3],
    pub is_seen: bool,
    pub families: Rc<str>,
    pub size: f64,
    pub weight: u16,
    /// The width of its letters in percent of the usual one.
    pub wide: f64,
    pub is_slanted: bool,
    pub anchor: Anchor,
    pub letter_room: f64,
    pub word_room: f64,
    /// Whether pairs of letters stand as near as their font asks for.
    pub moves_letters: bool,
    pub keeps_blanks: bool,
    pub is_turned: bool,
    pub line: Line,
    /// Below, through and above the letters.
    pub lines: [bool; 3],
    pub is_capital: Option<bool>,
    pub variables: Rc<HashMap<String, String>>,
    /// What the line is painted with that a sign at its end belongs to: how it is filled, and how it is drawn.
    pub context: Option<Rc<(Paint, Paint)>>,
}

impl Style {
    /// For something that only shows where others are seen.
    pub fn into_cutter(self) -> Self {
        Self {
            fill: Paint::Tone(Tone::BLACK),
            fill_opacity: 1.0,
            is_even_odd: self.clips_even_odd,
            stroke: Paint::None,
            markers: [const { None }; 3],
            ..self
        }
    }

    pub fn first() -> Self {
        Self {
            tone: Tone::BLACK,
            fill: Paint::Tone(Tone::BLACK),
            fill_opacity: 1.0,
            is_even_odd: false,
            clips_even_odd: false,
            stroke: Paint::None,
            stroke_opacity: 1.0,
            width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 4.0,
            dashes: Vec::new(),
            dash_start: 0.0,
            is_stroke_first: false,
            markers: [const { None }; 3],
            is_seen: true,
            families: "".into(),
            size: 16.0,
            weight: 400,
            wide: 100.0,
            is_slanted: false,
            anchor: Anchor::Start,
            letter_room: 0.0,
            word_room: 0.0,
            moves_letters: true,
            keeps_blanks: false,
            is_turned: false,
            line: Line::Foot,
            lines: [false; 3],
            is_capital: None,
            variables: Rc::default(),
            context: None,
        }
    }

    /// The value with the variables in it replaced.
    pub fn settled<'a>(&self, value: &'a str) -> Option<Cow<'a, str>> {
        const DEEPEST: usize = 8;
        if !value.contains("var(") {
            return Some(Cow::Borrowed(value));
        }
        let mut value = value.to_owned();
        for _ in 0..DEEPEST {
            let Some(start) = value.find("var(") else { return Some(Cow::Owned(value)) };
            let mut depth = 0;
            let length = value[start..].char_indices().find_map(|(at, sign)| {
                depth += i32::from(sign == '(') - i32::from(sign == ')');
                (sign == ')' && depth == 0).then_some(at)
            })?;
            let inside = &value[start + 4..start + length];
            let (name, other) = inside.split_once(',').map_or((inside, None), |(name, other)| (name, Some(other)));
            let found = self.variables.get(name.trim()).map(String::as_str).or(other)?.trim().to_owned();
            value.replace_range(start..=start + length, &found);
        }
        None
    }

    fn paint(&self, value: &str) -> Option<Paint> {
        if value.eq_ignore_ascii_case("none") {
            return Some(Paint::None);
        }
        if let Some((address, other)) = address(value) {
            let name = address.strip_prefix('#').unwrap_or(address);
            return Some(Paint::Link(name.into(), Tone::read(other, self.tone)));
        }
        match value {
            "context-fill" => self.context.as_ref().map(|context| context.0.clone()),
            "context-stroke" => self.context.as_ref().map(|context| context.1.clone()),
            _ => Tone::read(value, self.tone).map(Paint::Tone),
        }
    }

    /// The style of an element inside one with this style.
    pub fn of(&self, tree: &Tree, element: &Element, room: &Room) -> Self {
        let mut style = self.clone();
        let own: Vec<_> = tree.told.get(&from_ref(element)).into_iter().flatten().collect();
        let variables: Vec<_> = own.iter().filter(|(name, _)| name.starts_with("--")).collect();
        if !variables.is_empty() {
            let mut all = (*style.variables).clone();
            all.extend(variables.into_iter().map(|(name, value)| (name.clone(), value.clone())));
            style.variables = Rc::new(all);
        }
        if element.get("space").is_some() {
            style.keeps_blanks = element.get("space") == Some("preserve");
        }
        let get = |name: &str| {
            let value = tree.get(element, name).and_then(|value| self.settled_in(&style.variables, value))?;
            (!matches!(value.as_str(), "inherit" | "unset" | "revert")).then_some(value)
        };
        let value = |name: &str| get(name);
        let size = value("font-size").and_then(|text| {
            const NAMED: [(&str, f64); 7] = [
                ("xx-small", 9.0),
                ("x-small", 10.0),
                ("small", 13.0),
                ("medium", 16.0),
                ("large", 18.0),
                ("x-large", 24.0),
                ("xx-large", 32.0),
            ];
            let of_letters = Room { width: self.size, height: self.size, letters: self.size, ..*room };
            let named = NAMED.iter().find(|(name, _)| *name == text).map(|(_, size)| *size);
            named.or_else(|| match text.as_str() {
                "smaller" => Some(self.size / 1.2),
                "larger" => Some(self.size * 1.2),
                _ => of_letters.length(&text, Side::Across),
            })
        });
        let room = &Room { letters: size.unwrap_or(self.size), ..*room };
        let share_of = |name: &str| value(name).and_then(|text| share(&text));
        let mut next = style.clone();
        if let Some(size) = size {
            next.size = size.max(0.0);
        }
        if let Some(tone) = value("color").and_then(|text| Tone::read(&text, self.tone)) {
            next.tone = tone;
        }
        let of_tone = Self { tone: next.tone, ..self.clone() };
        if let Some(paint) = value("fill").and_then(|text| of_tone.paint(&text)) {
            next.fill = paint;
        }
        if let Some(paint) = value("stroke").and_then(|text| of_tone.paint(&text)) {
            next.stroke = paint;
        }
        next.fill_opacity = share_of("fill-opacity").unwrap_or(style.fill_opacity);
        next.stroke_opacity = share_of("stroke-opacity").unwrap_or(style.stroke_opacity);
        if let Some(rule) = value("fill-rule") {
            next.is_even_odd = rule == "evenodd";
        }
        if let Some(rule) = value("clip-rule") {
            next.clips_even_odd = rule == "evenodd";
        }
        if let Some(width) = value("stroke-width").and_then(|text| room.length(&text, Side::Both)) {
            next.width = width.max(0.0);
        }
        if let Some(cap) = value("stroke-linecap") {
            next.cap = match cap.as_str() {
                "round" => Cap::Round,
                "square" => Cap::Square,
                _ => Cap::Butt,
            };
        }
        if let Some(join) = value("stroke-linejoin") {
            next.join = match join.as_str() {
                "round" | "arcs" => Join::Round,
                "bevel" => Join::Bevel,
                _ => Join::Miter,
            };
        }
        if let Some(limit) = value("stroke-miterlimit").and_then(|text| Words::new(&text).number()) {
            next.miter_limit = limit.max(1.0);
        }
        if let Some(text) = value("stroke-dasharray") {
            let parts = text.split(|sign: char| sign.is_ascii_whitespace() || sign == ',').filter(|part| !part.is_empty());
            let dashes: Option<Vec<f64>> = parts.map(|part| room.length(part, Side::Both).filter(|dash| *dash >= 0.0)).collect();
            let mut dashes = dashes.filter(|dashes| dashes.iter().sum::<f64>() > 0.0).unwrap_or_default();
            if dashes.len() % 2 == 1 {
                dashes.extend_from_within(..);
            }
            next.dashes = dashes;
        }
        if let Some(start) = value("stroke-dashoffset").and_then(|text| room.length(&text, Side::Both)) {
            next.dash_start = start;
        }
        if let Some(order) = value("paint-order") {
            let place = |name: &str| order.find(name).unwrap_or(usize::MAX);
            next.is_stroke_first = place("stroke") < place("fill") && order != "normal";
        }
        for (marker, name) in next.markers.iter_mut().zip(["marker-start", "marker-mid", "marker-end"]) {
            if let Some(text) = value(name) {
                *marker = address(&text).and_then(|(address, _)| address.strip_prefix('#').map(Into::into));
            }
        }
        if let Some(seen) = value("visibility") {
            next.is_seen = seen == "visible";
        }
        if let Some(families) = value("font-family") {
            next.families = families.into();
        }
        if let Some(weight) = value("font-weight") {
            next.weight = match weight.as_str() {
                "bolder" => {
                    if self.weight < 600 {
                        700
                    } else {
                        900
                    }
                }
                "lighter" => {
                    if self.weight > 700 {
                        700
                    } else {
                        400
                    }
                }
                _ => weight_of(&weight).unwrap_or(style.weight),
            };
        }
        if let Some(wide) = value("font-width").or(value("font-stretch")) {
            next.wide = wide_of(&wide).unwrap_or(style.wide);
        }
        if let Some(slant) = value("font-style") {
            next.is_slanted = slant != "normal";
        }
        if let Some(anchor) = value("text-anchor") {
            next.anchor = match anchor.as_str() {
                "middle" => Anchor::Middle,
                "end" => Anchor::End,
                _ => Anchor::Start,
            };
        }
        for (room_between, name) in [(&mut next.letter_room, "letter-spacing"), (&mut next.word_room, "word-spacing")] {
            if let Some(text) = value(name) {
                *room_between = room.length(&text, Side::Across).unwrap_or(0.0);
            }
        }
        if let Some(way) = value("font-kerning") {
            next.moves_letters = way != "none";
        }
        if let Some(blanks) = value("white-space") {
            next.keeps_blanks = blanks.starts_with("pre") || blanks == "break-spaces";
        }
        if let Some(way) = value("direction") {
            next.is_turned = way == "rtl";
        }
        if let Some(line) = value("dominant-baseline").or(value("alignment-baseline")) {
            next.line = match line.as_str() {
                "middle" => Line::Middle,
                "central" => Line::Central,
                "hanging" => Line::Hanging,
                "text-before-edge" | "before-edge" | "text-top" | "top" => Line::Top,
                "text-after-edge" | "after-edge" | "text-bottom" | "ideographic" | "bottom" => Line::Bottom,
                _ => Line::Foot,
            };
        }
        if let Some(lines) = value("text-decoration").or(value("text-decoration-line")) {
            next.lines = ["underline", "line-through", "overline"].map(|name| lines.contains(name));
        }
        if let Some(form) = value("text-transform") {
            next.is_capital = match form.as_str() {
                "uppercase" => Some(true),
                "lowercase" => Some(false),
                _ => None,
            };
        }
        next
    }

    fn settled_in(&self, variables: &Rc<HashMap<String, String>>, value: &str) -> Option<String> {
        if !value.contains("var(") {
            return Some(value.to_owned());
        }
        let of_here = Self { variables: Rc::clone(variables), ..self.clone() };
        of_here.settled(value).map(Cow::into_owned)
    }
}

fn wide_of(text: &str) -> Option<f64> {
    Some(match text.trim() {
        "ultra-condensed" => 50.0,
        "extra-condensed" => 62.5,
        "condensed" => 75.0,
        "semi-condensed" => 87.5,
        "normal" => 100.0,
        "semi-expanded" => 112.5,
        "expanded" => 125.0,
        "extra-expanded" => 150.0,
        "ultra-expanded" => 200.0,
        text => text.strip_suffix('%')?.trim().parse::<f64>().ok().filter(|wide| (10.0..=1000.0).contains(wide))?,
    })
}

fn weight_of(text: &str) -> Option<u16> {
    match text.trim() {
        "normal" => Some(400),
        "bold" => Some(700),
        text => text.split_ascii_whitespace().next()?.parse::<f64>().ok().map(|weight| weight.clamp(1.0, 1000.0) as u16),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Room = Room { width: 100.0, height: 100.0, letters: 16.0, first_letters: 16.0 };

    fn tone(style: &Style) -> [u8; 3] {
        let Paint::Tone(tone) = &style.fill else { panic!("{:?}", style.fill) };
        tone.colour.bytes()
    }

    #[test]
    fn the_nearest_word_on_a_look_counts() {
        let text = "<svg><style>/* { */ .a{fill:#00f} g > .a, #x {fill:lime} rect.b {fill:red!important} @media print {.a{fill:black}} \
             .c:hover{fill:white}</style><g fill='yellow'><rect class='a'/><rect class='a b' style='fill:white'/><rect class='c'/>\
             <rect id='x' fill='red' style='fill: rgb(1,2,3)'/></g><rect class='a'/></svg>";
        let root = Element::read(text).unwrap();
        let tree = Tree::new(&root);
        let group = root.child("g").unwrap();
        let style = Style::first().of(&tree, group, &ROOM);
        let of_group: Vec<_> = group.children().map(|child| tone(&style.of(&tree, child, &ROOM))).collect();
        assert_eq!(of_group, [[0, 255, 0], [255, 0, 0], [255, 255, 0], [1, 2, 3]]);
        assert_eq!(tone(&Style::first().of(&tree, root.children().last().unwrap(), &ROOM)), [0, 0, 255]);
    }

    #[test]
    fn colours_with_how_solid_they_are() {
        for (text, alpha) in [
            ("#ff000080", 128.0 / 255.0),
            ("#f008", 8.0 / 15.0),
            ("rgba(1,2,3,.25)", 0.25),
            ("rgb(1 2 3 / 50%)", 0.5),
            ("red", 1.0),
            ("transparent", 0.0),
        ] {
            assert!((Tone::read(text, Tone::BLACK).unwrap().alpha - alpha).abs() < 1e-9, "{text}");
        }
        assert_eq!(Tone::read("#C0C0C0 icc-color(sRGB, 0.7, 0.7, 0.7)", Tone::BLACK).unwrap().colour.bytes(), [192; 3]);
        assert_eq!(Tone::read("nonsense", Tone::BLACK), None);
    }

    #[test]
    fn variables_and_what_takes_their_place() {
        let root =
            Element::read("<svg style='--a: var(--b, #0f0)'><g fill='var(--a)'/><g fill='var(--c, var(--a))'/></svg>").unwrap();
        let tree = Tree::new(&root);
        let style = Style::first().of(&tree, &root, &ROOM);
        assert!(root.children().all(|child| tone(&style.of(&tree, child, &ROOM)) == [0, 255, 0]));
    }

    #[test]
    fn letters_lines_and_dashes() {
        let root = Element::read(
            "<svg font-size='20'><text style='font: italic bold 1.5em/2 \"Segoe UI\", Arial; letter-spacing: .1em' \
             stroke-dasharray='1,2 3' text-decoration='underline'/></svg>",
        )
        .unwrap();
        let tree = Tree::new(&root);
        let style = Style::first().of(&tree, &root, &ROOM).of(&tree, root.children().next().unwrap(), &ROOM);
        assert_eq!((style.size, style.weight, style.is_slanted), (30.0, 700, true));
        assert_eq!(&*style.families, "\"Segoe UI\", Arial");
        assert_eq!(
            (style.letter_room, style.dashes, style.lines),
            (3.0, vec![1.0, 2.0, 3.0, 1.0, 2.0, 3.0], [true, false, false])
        );
    }

    #[test]
    fn places_among_others() {
        let root = Element::read(
            "<svg><style>rect:nth-child(odd){fill:red} rect:last-child{fill:lime}</style><rect/><rect/><rect/></svg>",
        )
        .unwrap();
        let tree = Tree::new(&root);
        let found: Vec<_> = root.children().skip(1).map(|child| tone(&Style::first().of(&tree, child, &ROOM))).collect();
        assert_eq!(found, [[0; 3], [255, 0, 0], [0, 255, 0]]);
    }
}
