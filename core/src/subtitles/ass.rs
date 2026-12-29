//! ASS files and the older SSA: subtitles with styles, places and commands between the words.

use std::collections::HashMap;

use super::time::{self, Time};
use super::{Cue, FONTS, Look, Lost, NOTES, Place, Subtitles, mend};

const MOVES: &str = "movement, fades and other effects are not there";
const DRAWINGS: &str = "drawings are not there";

/// Keeps players from taking what follows a backslash for a command.
const JOINED: char = '\u{2060}';

/// In how many dots a file counts the picture.
#[derive(Clone, Copy)]
pub struct Screen(f64, f64);

impl Screen {
    /// What players take when the file does not tell.
    pub const USUAL: Self = Self(384.0, 288.0);
}

/// White is what players show without being told, and hardly anybody sees the shades beside it.
pub fn unless_white(colour: [u8; 3]) -> Option<[u8; 3]> {
    Some(colour).filter(|colour| colour.iter().any(|&part| part < 0xF0))
}

#[derive(Clone, Debug)]
struct Style {
    look: Look,
    zone: u8,
    font: String,
    /// How far the text stands from the edge above or below it.
    margin: f64,
    is_hidden: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self { look: Look::default(), zone: 2, font: FONT.into(), margin: 0.0, is_hidden: false }
    }
}

const FONT: &str = "Arial";

/// Blue, green and red in hexadecimal digits or as one number, with what can be seen through them before.
fn colour(text: &str) -> Option<(u8, [u8; 3])> {
    let text = text.trim().trim_matches('&');
    let number = match text.strip_prefix(['H', 'h']) {
        Some(digits) => {
            let end = digits.find(|sign: char| !sign.is_ascii_hexdigit()).unwrap_or(digits.len());
            u32::from_str_radix(&digits[..end.min(8)], 16).ok()?
        }
        None => text.parse::<i64>().ok()? as u32,
    };
    let [clear, blue, green, red] = number.to_be_bytes();
    Some((clear, [red, green, blue]))
}

/// The places of the older files: 1 to 3 below, 5 to 7 above, 9 to 11 in the middle.
fn older(number: u8) -> Option<u8> {
    Some(match number {
        1..=3 => number,
        5..=7 => number + 2,
        9..=11 => number - 5,
        _ => return None,
    })
}

/// What the commands before a word have changed.
struct State<'a> {
    style: Style,
    styles: &'a HashMap<String, Style>,
    screen: Screen,
    look: Look,
    place: Place,
    is_placed: bool,
    has_point: bool,
    is_hidden: bool,
    draws: bool,
    /// Whether `\n` begins a new line.
    breaks: bool,
    /// In hundredths of a second, how long the words before took to light up.
    lit: Option<i64>,
    lights: Option<i64>,
}

/// The commands that are looked for, those first whose names begin like others.
const COMMANDS: &[&str] = &[
    "alpha", "iclip", "xbord", "ybord", "xshad", "yshad", "blur", "bord", "clip", "fade", "fscx", "fscy", "move", "shad", "fad",
    "fax", "fay", "frx", "fry", "frz", "fsc", "fsp", "org", "pbo", "pos", "1a", "1c", "2a", "2c", "3a", "3c", "4a", "4c", "an",
    "be", "fe", "fn", "fr", "fs", "kf", "ko", "kt", "K", "a", "b", "c", "i", "k", "p", "q", "r", "s", "t", "u",
];

/// The commands of one pair of braces, each with what stands behind its name.
fn commands(block: &str) -> Vec<(&str, &str)> {
    let mut found = Vec::new();
    let mut depth = 0;
    let mut from = None;
    let bytes = block.as_bytes();
    for at in 0..=bytes.len() {
        match bytes.get(at) {
            Some(b'(') => depth += 1,
            Some(b')') => depth = 0,
            Some(b'\\') | None if depth == 0 || at == bytes.len() => {
                if let Some(from) = from {
                    let command = block[from..at].trim();
                    let known = COMMANDS.iter().find(|name| command.starts_with(*name));
                    found.extend(known.map(|name| (*name, command[name.len()..].trim())));
                }
                from = Some(at + 1);
            }
            _ => {}
        }
    }
    found
}

fn numbers(text: &str) -> Vec<f64> {
    let inner = text.trim_start_matches('(').trim_end_matches(')');
    inner.split(',').filter_map(|number| number.trim().parse().ok()).filter(|number: &f64| number.is_finite()).collect()
}

impl State<'_> {
    fn new(style: Style, styles: &HashMap<String, Style>, screen: Screen, breaks: bool) -> State<'_> {
        State {
            look: style.look,
            place: Place { zone: style.zone, at: None },
            is_hidden: style.is_hidden,
            style,
            styles,
            screen,
            is_placed: false,
            has_point: false,
            draws: false,
            breaks,
            lit: None,
            lights: None,
        }
    }

    fn stand(&mut self, zone: Option<u8>) {
        if let Some(zone) = zone.filter(|zone| (1..=9).contains(zone) && !self.is_placed) {
            self.place.zone = zone;
            self.is_placed = true;
        }
    }

    fn obey(&mut self, block: &str, lost: &mut Lost) {
        for (name, value) in commands(block) {
            let own = self.style.look;
            let number = value.parse::<i64>().ok();
            let flag = |usual: bool| number.map_or(usual, |number| number != 0);
            match name {
                "b" => self.look.bold = number.map_or(own.bold, |number| number.abs() == 1 || number >= 600),
                "i" => self.look.italic = flag(own.italic),
                "u" => self.look.underline = flag(own.underline),
                "s" => self.look.strike = flag(own.strike),
                "c" | "1c" => self.look.colour = colour(value).map_or(own.colour, |(_, colour)| unless_white(colour)),
                "alpha" | "1a" => self.is_hidden = colour(value).map_or(self.style.is_hidden, |(_, [clear, ..])| clear > 0xF0),
                "an" => self.stand(number.and_then(|number| number.try_into().ok())),
                "a" => self.stand(number.and_then(|number| older(number.try_into().ok()?))),
                "pos" | "move" => {
                    lost.add_if(name == "move", MOVES);
                    if let ([x, y, ..], false) = (&numbers(value)[..], self.has_point) {
                        self.place.at = Some((x / self.screen.0, y / self.screen.1));
                        self.has_point = true;
                    }
                }
                "r" => {
                    let style = self.styles.get(&value.to_lowercase()).cloned();
                    let style = style.unwrap_or_else(|| self.style.clone());
                    (self.look, self.is_hidden) = (style.look, style.is_hidden);
                }
                "p" => self.draws = flag(false),
                "q" => self.breaks = number == Some(2),
                "k" | "K" | "kf" | "ko" => {
                    let before = self.lit.unwrap_or(0);
                    self.lights = Some(before).filter(|&before| before > 0);
                    self.lit = Some(before + number.unwrap_or(0).clamp(0, 1_000_000));
                }
                "kt" | "pbo" | "fe" => {}
                "t" | "fad" | "fade" | "org" | "clip" | "iclip" | "frx" | "fry" | "frz" | "fr" | "fax" | "fay" => lost.add(MOVES),
                _ => lost.add(FONTS),
            }
        }
    }

    fn read(&mut self, text: &str, cue: &mut Cue, lost: &mut Lost) {
        let mut rest = text;
        while let Some(sign) = rest.chars().next() {
            let mut length = sign.len_utf8();
            let next = rest[length..].chars().next();
            let shown = match (sign, next) {
                ('{', _) if let Some(end) = rest.find('}') => {
                    length = end + 1;
                    let block = &rest[1..end];
                    lost.add_if(!block.contains('\\') && !block.trim().is_empty(), NOTES);
                    self.obey(block, lost);
                    ""
                }
                ('\\', Some(mark @ ('N' | 'n' | 'h' | '{' | '}' | JOINED))) => {
                    length += mark.len_utf8();
                    match mark {
                        'n' if !self.breaks => " ",
                        'N' | 'n' => "\n",
                        'h' => "\u{A0}",
                        '{' => "{",
                        '}' => "}",
                        _ => "\\",
                    }
                }
                _ => {
                    let end = rest[length..].find(['\\', '{']).map_or(rest.len(), |end| length + end);
                    length = end;
                    &rest[..end]
                }
            };
            lost.add_if(self.draws && !shown.trim().is_empty(), DRAWINGS);
            if !self.draws && !self.is_hidden {
                cue.push(shown, self.look, self.lights.map(|lights| cue.begin + lights * 10));
            }
            rest = &rest[length..];
        }
    }
}

/// Takes over what commands between the words of other files say.
pub fn override_look(block: &str, look: &mut Look, place: &mut Place, screen: Screen, lost: &mut Lost) {
    let styles = HashMap::new();
    let mut state = State::new(Style::default(), &styles, screen, false);
    (state.look, state.place) = (*look, *place);
    state.obey(block, lost);
    (*look, *place) = (state.look, state.place);
}

/// The fields of a line, by the names that the line `Format:` gave them.
struct Fields(Vec<String>);

impl Fields {
    fn named(names: &str) -> Self {
        Self(names.split(',').map(|name| name.trim().to_lowercase()).collect())
    }

    /// The last field may have commas in it.
    fn of<'a>(&'a self, line: &'a str) -> impl Fn(&str) -> &'a str {
        let values: Vec<_> = line.splitn(self.0.len(), ',').collect();
        move |name| {
            let place = self.0.iter().position(|known| known == name);
            place.and_then(|place| values.get(place)).copied().unwrap_or("").trim_matches([' ', '\t'])
        }
    }
}

const NEW_STYLE: &str = "Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding";
const OLD_STYLE: &str = "Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, TertiaryColour, BackColour, Bold, Italic, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, AlphaLevel, Encoding";
const EVENT: &str = "Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text";

fn style_of<'a>(field: impl Fn(&str) -> &'a str, is_old: bool) -> (String, Style) {
    let is_set = |name: &str| field(name).parse::<i64>().is_ok_and(|number| number != 0);
    let (clear, colour) = colour(field("primarycolour")).unwrap_or((0, [255; 3]));
    let look = Look {
        bold: is_set("bold"),
        italic: is_set("italic"),
        underline: is_set("underline"),
        strike: is_set("strikeout"),
        colour: unless_white(colour),
    };
    let zone = field("alignment").parse::<u8>().ok();
    let zone = if is_old { zone.and_then(older) } else { zone.filter(|zone| (1..=9).contains(zone)) };
    let style = Style {
        look,
        zone: zone.unwrap_or(2),
        font: field("fontname").trim_start_matches('@').to_owned(),
        margin: field("marginv").parse().unwrap_or(0.0),
        is_hidden: !is_old && clear > 0xF0,
    };
    (field("name").trim_start_matches('*').to_lowercase(), style)
}

pub fn read(text: &str, lost: &mut Lost) -> Subtitles {
    let lines = time::lines(text);
    let has = |section: &str| lines.iter().any(|line| line.trim_start().to_lowercase().starts_with(section));
    let is_old = has("[v4 ") && !has("[v4+");
    let (mut width, mut height, mut breaks) = (None, None, false);
    let mut style_fields = Fields::named(if is_old { OLD_STYLE } else { NEW_STYLE });
    let mut event_fields = Fields::named(EVENT);
    let mut styles: HashMap<String, Style> = HashMap::new();
    let mut events = Vec::new();
    let mut section = String::new();
    for line in &lines {
        let line = line.trim_start();
        if line.starts_with('[') && line.trim_end().ends_with(']') {
            section = line.trim_end().to_lowercase();
            lost.add_if(section == "[fonts]", FONTS);
            lost.add_if(section == "[graphics]", DRAWINGS);
            continue;
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.strip_prefix(' ').unwrap_or(value);
        match name.trim_end().to_lowercase().as_str() {
            "playresx" => width = value.trim().parse::<f64>().ok().filter(|&width| width >= 1.0),
            "playresy" => height = value.trim().parse::<f64>().ok().filter(|&height| height >= 1.0),
            "wrapstyle" => breaks = value.trim() == "2",
            "format" if section.contains("style") => style_fields = Fields::named(value),
            "format" if section == "[events]" => {
                let own = Fields::named(value);
                // A damaged line is worth less than the order that nearly all files have.
                if ["start", "end", "text"].iter().all(|name| own.0.iter().any(|known| known == name)) {
                    event_fields = own;
                }
            }
            "style" => styles.extend([style_of(style_fields.of(value), is_old)]),
            "dialogue" => events.push(value),
            "comment" => lost.add(NOTES),
            _ => {}
        }
    }
    let screen = match (width, height) {
        (Some(width), Some(height)) => Screen(width, height),
        (Some(width), None) => Screen(width, width * 0.75),
        (None, Some(height)) => Screen(height / 0.75, height),
        (None, None) => Screen::USUAL,
    };
    let usual = styles.get("default").cloned().unwrap_or_default();
    let mut used: Option<String> = None;
    let mut cues = Vec::new();
    for event in events {
        let field = event_fields.of(event);
        let (Some((begin, _)), end) = (time::read(field("start")), time::read(field("end"))) else {
            lost.add(super::NOT_READ);
            continue;
        };
        let name = field("style").trim_start_matches('*').to_lowercase();
        let style = styles.get(&name).unwrap_or(&usual).clone();
        lost.add_if(style.font != FONT || used.as_ref().is_some_and(|used| *used != name), FONTS);
        lost.add_if(!field("effect").is_empty(), MOVES);
        used = Some(name);
        let mut cue =
            Cue { begin, end: end.map_or(mend::NO_END, |(end, _)| end), voice: field("name").to_owned(), ..Cue::default() };
        let margin = field("marginv").parse().ok().filter(|&margin: &f64| margin > 0.0).unwrap_or(style.margin) / screen.1;
        let mut state = State::new(style, &styles, screen, breaks);
        state.read(field("text"), &mut cue, lost);
        cue.place = state.place;
        raise(&mut cue.place, margin);
        cues.push(cue);
    }
    Subtitles { cues: joined(cues), rate: None }
}

/// Text far from its edge stands elsewhere, though no command says so.
fn raise(place: &mut Place, margin: f64) {
    const FAR: f64 = 0.15;
    if place.at.is_none() && (FAR..1.0).contains(&margin) && !(4..=6).contains(&place.zone) {
        let x = [0.03, 0.5, 0.97][usize::from((place.zone - 1) % 3)];
        place.at = Some((x, if place.zone > 6 { margin } else { 1.0 - margin }));
    }
}

/// Signs are often written once for every picture of the video, or as several layers above each other. Each stays once.
fn joined(mut cues: Vec<Cue>) -> Vec<Cue> {
    const NEAR: Time = 50;
    cues.sort_by_key(|cue| cue.begin);
    let mut last: HashMap<String, usize> = HashMap::new();
    let mut kept: Vec<Cue> = Vec::new();
    for cue in cues {
        let text = cue.text().trim().to_owned();
        let known = last.get(&text).and_then(|&at| kept.get_mut(at)).filter(|known| cue.begin <= known.end.saturating_add(NEAR));
        match known {
            Some(known) if cue.end > cue.begin && known.end > known.begin => known.end = known.end.max(cue.end),
            _ => {
                last.insert(text, kept.len());
                kept.push(cue);
            }
        }
    }
    kept
}

const HEAD: &str = "[Script Info]
ScriptType: v4.00+
WrapStyle: 0
ScaledBorderAndShadow: yes
PlayResX: 1920
PlayResY: 1080

[V4+ Styles]
Format: ";

/// As large, as white and as far from the edge as players show subtitles without a style.
const USUAL: &str = "Style: Default,Arial,60,&H00FFFFFF,&H00A0A0A0,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,3,1,2,60,60,50,1";

pub fn write(subtitles: &Subtitles, lost: &mut Lost) -> String {
    let has_parts = subtitles.cues.iter().any(|cue| cue.begin % 10 != 0 || cue.end % 10 != 0);
    lost.add_if(has_parts, super::HUNDREDTHS);
    let mut out = format!("{HEAD}{NEW_STYLE}\n{USUAL}\n\n[Events]\nFormat: {EVENT}\n");
    for cue in &subtitles.cues {
        let [begin, end] = [cue.begin, cue.end].map(|time| time::written(time, 1, 2, '.'));
        let voice = cue.voice.replace([',', '\n'], " ");
        out += &format!("Dialogue: 0,{begin},{end},Default,{voice},0,0,0,,{}\n", line(cue));
    }
    out
}

fn line(cue: &Cue) -> String {
    let mut out = String::new();
    let mut block = String::new();
    if let Some((x, y)) = cue.place.at {
        block += &format!("\\an{}\\pos({},{})", cue.place.zone, (x * 1920.0).round(), (y * 1080.0).round());
    } else if cue.place.zone != 2 {
        block += &format!("\\an{}", cue.place.zone);
    }
    let sings = cue.spans.iter().any(|span| span.lights.is_some());
    let mut before = Look::default();
    let mut lit = None;
    for (at, span) in cue.spans.iter().enumerate() {
        if sings && (at == 0 || span.lights != lit) {
            let from = span.lights.unwrap_or(cue.begin);
            let later = cue.spans[at..].iter().find(|later| later.lights != span.lights);
            let to = later.map_or(cue.end, |later| later.lights.unwrap_or(from));
            block += &format!("\\k{}", ((to - cue.begin + 5) / 10 - (from - cue.begin + 5) / 10).max(0));
        }
        lit = span.lights;
        block += &difference(before, span.look);
        before = span.look;
        if !block.is_empty() {
            out += &format!("{{{block}}}");
            block.clear();
        }
        out += &escaped(&span.text);
    }
    out
}

fn difference(before: Look, now: Look) -> String {
    let mut block = String::new();
    let flags = [
        ('b', before.bold, now.bold),
        ('i', before.italic, now.italic),
        ('u', before.underline, now.underline),
        ('s', before.strike, now.strike),
    ];
    for (name, _, now) in flags.into_iter().filter(|(_, before, now)| before != now) {
        block += &format!("\\{name}{}", u8::from(now));
    }
    if before.colour != now.colour {
        block += &now.colour.map_or("\\c".into(), |[r, g, b]| format!("\\c&H{b:02X}{g:02X}{r:02X}&"));
    }
    block
}

fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut signs = text.chars().peekable();
    while let Some(sign) = signs.next() {
        match sign {
            '\n' => out += "\\N",
            '\u{A0}' => out += "\\h",
            '{' | '}' => out.extend(['\\', sign]),
            '\\' if signs.peek().is_none_or(|next| "Nnh{}\n\u{A0}".contains(*next)) => out.extend(['\\', JOINED]),
            _ => out.push(sign),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "[Script Info]
PlayResX: 1000
PlayResY: 500
[V4+ Styles]
Format: Name, Fontname, PrimaryColour, Bold, Italic, Alignment, MarginV
Style: Default,Arial,&H00FFFFFF,0,0,2,10
Style: Sign,Arial,&H0000FFFF,-1,0,8,10
Style: High,Arial,&H00FFFFFF,0,0,2,200
[Events]
Format: Layer, Start, End, Style, Name, Effect, Text
";

    fn cues(events: &str) -> (Vec<Cue>, Vec<String>) {
        let mut lost = Lost::default();
        let cues = read(&format!("{FILE}{events}"), &mut lost).cues;
        (cues, lost.0)
    }

    #[test]
    fn commands_change_what_follows() {
        let text = r"a{\i1\c&H0000FF&}b{\r}c\Nd\ne\hf, g{\p1}m 0 0{\p0}\{x\}";
        let (cues, lost) = cues(&format!("Dialogue: 0,0:00:01.00,0:00:02.50,Default,Ad Soyad,,{text}\n"));
        let red = Look { italic: true, colour: Some([255, 0, 0]), ..Look::default() };
        let looks: Vec<_> = cues[0].spans.iter().map(|span| (span.text.as_str(), span.look)).collect();
        assert_eq!(looks, [("a", Look::default()), ("b", red), ("c\nd e\u{A0}f, g{x}", Look::default())]);
        assert_eq!((cues[0].begin, cues[0].end, cues[0].voice.as_str()), (1000, 2500, "Ad Soyad"));
        assert_eq!(lost, [DRAWINGS]);
    }

    #[test]
    fn places_come_from_styles_margins_and_commands() {
        let (cues, _) = cues(
            r"Dialogue: 0,0:00:01.00,0:00:02.00,Sign,,,a
Dialogue: 0,0:00:02.00,0:00:03.00,High,,,b
Dialogue: 0,0:00:03.00,0:00:04.00,Default,,,{\an5\pos(100,250)\pos(1,1)}c
Dialogue: 0,0:00:04.00,0:00:05.00,Default,,,{\a6}d
",
        );
        let places: Vec<_> = cues.iter().map(|cue| (cue.place.zone, cue.place.at, cue.place.nearest())).collect();
        assert_eq!(places, [(8, None, 8), (2, Some((0.5, 0.6)), 5), (5, Some((0.1, 0.5)), 4), (8, None, 8)]);
        assert_eq!(cues[0].spans[0].look, Look { bold: true, colour: Some([255, 255, 0]), ..Look::default() });
    }

    #[test]
    fn a_sign_in_many_pictures_is_one() {
        let (cues, _) = cues(
            "Dialogue: 0,0:00:01.00,0:00:01.04,Sign,,,a
Dialogue: 1,0:00:01.00,0:00:01.04,Sign,,,a
Dialogue: 0,0:00:01.04,0:00:01.08,Sign,,,a
Dialogue: 0,0:00:09.00,0:00:10.00,Sign,,,a
",
        );
        assert_eq!(cues.iter().map(|cue| (cue.begin, cue.end)).collect::<Vec<_>>(), [(1000, 1080), (9000, 10000)]);
    }

    #[test]
    fn what_is_written_is_read_as_the_same() {
        let mut cue = Cue { begin: 1000, end: 3000, place: Place { zone: 7, at: Some((0.25, 0.5)) }, ..Cue::default() };
        cue.push(r"{a} \Nb \", Look { bold: true, colour: Some([1, 2, 3]), ..Look::default() }, None);
        cue.push("\nc", Look::default(), Some(1500));
        cue.push(" d", Look::default(), Some(2000));
        let cues = vec![cue];
        let written = write(&Subtitles { cues: cues.clone(), rate: None }, &mut Lost::default());
        assert!(written.contains(r"\k50") && written.contains(r"\k100"), "{written}");
        assert_eq!(read(&written, &mut Lost::default()).cues, cues);
    }

    #[test]
    fn colours_are_read_in_both_ways() {
        assert_eq!(colour("&H80112233&"), Some((0x80, [0x33, 0x22, 0x11])));
        assert_eq!(colour("&HFF0000"), Some((0, [0, 0, 255])));
        assert_eq!(colour("65535"), Some((0, [255, 255, 0])));
        assert_eq!(colour("red"), None);
    }
}
