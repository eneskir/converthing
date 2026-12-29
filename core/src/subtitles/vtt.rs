//! VTT files, the subtitles of web pages.

use std::collections::BTreeSet;

use crate::css;

use super::markup::{self, Change, Habit, Part, Styles};
use super::srt::{self, Block};
use super::time;
use super::{Cue, FONTS, Lost, NOT_READ, NOTES, Place, Subtitles, mend};

/// A line and the room above it, in parts of the picture.
const LINE: f64 = 0.06;
/// So near to an edge a text stands at it.
const EDGE: f64 = 0.12;

const UPRIGHT: &str = "text that ran from top to bottom runs across";
const ROLLED: &str = "lines that rolled up and stood twice stand once";

pub fn read(text: &str, lost: &mut Lost) -> Subtitles {
    let lines = time::lines(text);
    let (head, blocks) = srt::blocks(&lines);
    let mut styles = Styles::default();
    let mut is_strange = extra(&head, true, &mut styles, lost);
    let mut cues = Vec::new();
    let mut texts = Vec::new();
    for Block { timing, name, lines } in blocks {
        lost.add_if(!name.is_empty() && name.parse::<u32>().is_err(), NOTES);
        let cue = srt::cue(&timing, &cues);
        // An empty line ends the text; behind it there can be notes and styles.
        let start = lines.iter().position(|line| !line.trim().is_empty()).unwrap_or(0);
        let end = lines[start..].iter().position(|line| line.is_empty()).map_or(lines.len(), |end| start + end);
        is_strange |= extra(&lines[end..], false, &mut styles, lost);
        cues.push(cue);
        texts.push((lines[start..end].join("\n"), timing.rest, name));
    }
    for (cue, (text, settings, name)) in cues.iter_mut().zip(texts) {
        let own = styles.known.get(&format!("#{name}")).copied();
        let of_all = styles.known.get("").copied();
        if let Some(own) = own {
            styles.known.insert(String::new(), of_all.unwrap_or_default().with(own));
        }
        markup::read(&text, Habit::Vtt, &styles, cue, lost);
        if own.is_some() {
            styles.known.insert(String::new(), of_all.unwrap_or_default());
        }
        lost.add_if(settings.contains("vertical:"), UPRIGHT);
        settle(settings, &cue.text(), cue);
    }
    lost.add_if(is_strange, NOT_READ);
    lost.add_if(mend::unroll(&mut cues), ROLLED);
    Subtitles { cues, rate: None }
}

/// Reads what stands between the subtitles, and tells whether something there is of no use.
fn extra(lines: &[&str], is_head: bool, styles: &mut Styles, lost: &mut Lost) -> bool {
    let mut is_strange = false;
    for (number, block) in lines.split(|line| line.trim().is_empty()).filter(|block| !block.is_empty()).enumerate() {
        let first = block[0].trim();
        if first.starts_with("NOTE") {
            lost.add(NOTES);
        } else if first.starts_with("STYLE") || first.starts_with("Style:") {
            sheet(&block[1..].join("\n"), styles, lost);
        } else if !(is_head && number == 0 && first.trim_start_matches('\u{FEFF}').starts_with("WEBVTT")
            || first.starts_with("REGION"))
        {
            is_strange = true;
        }
    }
    is_strange
}

/// Takes the rules of a style sheet that can be kept.
fn sheet(text: &str, styles: &mut Styles, lost: &mut Lost) {
    for rule in text.split('}') {
        let Some((selectors, declarations)) = rule.split_once('{') else { continue };
        let mut change = Change::default();
        for declaration in declarations.split(';') {
            let Some((name, value)) = declaration.split_once(':') else { continue };
            let value = value.trim().to_lowercase();
            match name.trim().to_lowercase().as_str() {
                "color" => change.colour = css::plain(&value),
                "font-weight" => {
                    change.bold = Some(value.starts_with("bold") || value.parse().is_ok_and(|weight: u32| weight >= 600))
                }
                "font-style" => change.italic = Some(value == "italic" || value == "oblique"),
                "text-decoration" | "text-decoration-line" => {
                    change.underline = Some(value.contains("underline"));
                    change.strike = Some(value.contains("line-through"));
                }
                _ => lost.add(FONTS),
            }
        }
        for selector in selectors.split(',') {
            let Some(rest) = selector.trim().strip_prefix("::cue") else { continue };
            let name = rest.trim_start_matches('(').trim_end_matches(')').trim();
            // Of `c.name` only the class counts, as nothing else is called so.
            let name = name.strip_prefix(['c', 'v']).filter(|name| name.starts_with(['.', '['])).unwrap_or(name);
            let known = styles.known.entry(name.replace('\'', "\"").replace('\\', "")).or_default();
            *known = known.with(change);
        }
    }
}

/// Reads the settings behind the times. How high the text is and which way it runs decide what they mean.
pub fn settle(settings: &str, text: &str, cue: &mut Cue) {
    let (mut side, mut across, mut line) = (None, None, None);
    let percent = |value: &str| {
        let number = value.split(',').next().unwrap_or("").strip_suffix('%')?;
        number.parse::<f64>().ok().filter(|part| (0.0..=100.0).contains(part)).map(|part| part / 100.0)
    };
    for (name, value) in settings.split_whitespace().filter_map(|word| word.split_once(':')) {
        match name {
            "align" => {
                side = match value {
                    "left" => Some(0),
                    "right" => Some(2),
                    "start" => Some(if runs_left(text) { 2 } else { 0 }),
                    "end" => Some(if runs_left(text) { 0 } else { 2 }),
                    _ => Some(1),
                }
            }
            "position" => across = percent(value).map(|part| (part, value.rsplit_once(',').map(|(_, anchor)| anchor))),
            "line" => line = Some(value),
            _ => {}
        }
    }
    let height = LINE * text.trim().lines().count().max(1) as f64;
    let top = line.and_then(|line| {
        let anchor = line.rsplit_once(',').map(|(_, anchor)| anchor);
        let top = match percent(line) {
            Some(part) => match anchor {
                Some("end") => part - height,
                Some("center") => part - height / 2.0,
                _ => part,
            },
            None => match line.split(',').next()?.parse::<f64>().ok()? {
                number if number < 0.0 => 1.0 + number * LINE,
                number => number * LINE,
            },
        };
        // Players push it back into the picture.
        Some(top.clamp(0.0, (1.0 - height).max(0.0)))
    });
    let row = match top {
        Some(top) if top < EDGE => 2,
        Some(top) if top + height < 1.0 - EDGE => 1,
        _ => 0,
    };
    let is_exact = top.is_some_and(|top| row == 1 && (top + height / 2.0 - 0.5).abs() > 0.02 || row == 2 && top > LINE / 2.0)
        || across.is_some_and(|(part, _)| {
            let usual = [0.0, 0.5, 1.0][side.unwrap_or(1)];
            (part - usual).abs() > 0.05
        });
    let side = match across {
        Some((_, Some("line-left" | "start"))) => 0,
        Some((_, Some("line-right" | "end"))) => 2,
        Some((_, Some("center" | "middle"))) => 1,
        _ => side.unwrap_or(1),
    };
    let zone = [1, 4, 7][row] + side as u8;
    let at = is_exact.then(|| {
        let x = across.map_or([0.0, 0.5, 1.0][side], |(part, _)| part);
        let top = top.unwrap_or(1.0 - LINE / 2.0 - height);
        (x, top + height * [1.0, 0.5, 0.0][row])
    });
    if zone != 2 || at.is_some() {
        cue.place = Place { zone, at };
    }
}

/// Whether the first letter belongs to a script that is written from right to left.
fn runs_left(text: &str) -> bool {
    let first = text.chars().find(|sign| sign.is_alphabetic());
    first.is_some_and(|sign| matches!(sign, '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}'))
}

/// The settings that put a text at its place. Some browsers know no others than these, and pass over all of what they do not
/// know.
fn settings(place: Place, lines: usize) -> String {
    let mut out = String::new();
    let (row, side) = ((place.zone - 1) / 3, usize::from((place.zone - 1) % 3));
    let height = LINE * lines as f64;
    match place.at {
        Some((x, y)) => {
            let top = y - height * [1.0, 0.5, 0.0][usize::from(row)];
            out += &format!(" position:{} line:{}", percent(x), percent(top.min(1.0 - height)));
        }
        None if row == 2 => out += " line:0",
        None if row == 1 => out += &format!(" line:{}", percent(0.5 - height / 2.0)),
        None => {}
    }
    out + ["", " align:left", " align:right"][[1, 0, 2][side]]
}

fn percent(part: f64) -> String {
    let text = format!("{:.2}", part.clamp(0.0, 1.0) * 100.0);
    format!("{}%", text.trim_end_matches('0').trim_end_matches('.'))
}

/// The colours that have a class of their own in every player.
const CLASSES: [(&str, [u8; 3]); 7] = [
    ("lime", [0, 255, 0]),
    ("cyan", [0, 255, 255]),
    ("red", [255, 0, 0]),
    ("yellow", [255, 255, 0]),
    ("magenta", [255, 0, 255]),
    ("blue", [0, 0, 255]),
    ("black", [0, 0, 0]),
];

pub fn is_common(colour: [u8; 3]) -> bool {
    CLASSES.iter().any(|(_, known)| *known == colour)
}

fn class([r, g, b]: [u8; 3]) -> String {
    let known = CLASSES.iter().find(|(_, colour)| *colour == [r, g, b]);
    known.map_or_else(|| format!("c{r:02x}{g:02x}{b:02x}"), |(name, _)| (*name).to_owned())
}

pub fn write(subtitles: &Subtitles, _: &mut Lost) -> String {
    let looks = || subtitles.cues.iter().flat_map(|cue| cue.spans.iter().map(|span| span.look));
    let colours: BTreeSet<_> = looks().filter_map(|look| look.colour).collect();
    let mut rules: Vec<_> = colours
        .into_iter()
        .filter(|&colour| !is_common(colour))
        .map(|[r, g, b]| format!("::cue(.{}) {{ color: #{r:02x}{g:02x}{b:02x}; }}\n", class([r, g, b])))
        .collect();
    if looks().any(|look| look.strike) {
        rules.push("::cue(.strike) { text-decoration: line-through; }\n".into());
    }
    let mut out = String::from("WEBVTT\n");
    if !rules.is_empty() {
        out += &format!("\nSTYLE\n{}", rules.concat());
    }
    for cue in &subtitles.cues {
        let [begin, end] = [cue.begin, cue.end].map(|time| time::written(time, 2, 3, '.'));
        let settings = settings(cue.place, cue.text().lines().count().max(1));
        let voice =
            if cue.voice.is_empty() { String::new() } else { format!("<v {}>", markup::for_vtt(&cue.voice.replace('\n', " "))) };
        let lit = |time| format!("<{}>", time::written(time, 2, 3, '.'));
        let text = markup::write(&cue.spans, tags, markup::for_vtt, lit);
        out += &format!("\n{begin} --> {end}{settings}\n{voice}{text}\n");
    }
    out
}

fn tags(part: Part) -> (String, String) {
    let (open, close) = match part {
        Part::Colour(colour) => return (format!("<c.{}>", class(colour)), "</c>".into()),
        Part::Bold => ("<b>", "</b>"),
        Part::Italic => ("<i>", "</i>"),
        Part::Underline => ("<u>", "</u>"),
        Part::Strike => ("<c.strike>", "</c>"),
    };
    (open.into(), close.into())
}

#[cfg(test)]
mod tests {
    use super::super::Look;
    use super::*;

    fn one(text: &str) -> (Cue, Vec<String>) {
        let mut lost = Lost::default();
        let mut cues = read(text, &mut lost).cues;
        (cues.remove(0), lost.0)
    }

    #[test]
    fn settings_say_where_the_text_stands() {
        for (settings, zone, at) in [
            ("", 2, None),
            ("line:0", 8, None),
            ("line:0%", 8, None),
            ("line:-1", 2, None),
            ("line:90%", 2, None),
            ("align:left", 1, None),
            ("align:start line:1", 7, Some((0.0, 0.06))),
            ("align:right position:100% line:0", 9, None),
            ("position:20%", 2, Some((0.2, 0.97))),
            ("line:40%", 5, Some((0.5, 0.43))),
            ("line:46%,end position:30%,line-left", 4, Some((0.3, 0.43))),
            ("line:x align:y region:z size:40%", 2, None),
        ] {
            let mut cue = Cue::default();
            settle(settings, "a", &mut cue);
            let near = cue.place.at.zip(at).is_none_or(|(one, other)| (one.0 - other.0).abs() + (one.1 - other.1).abs() < 0.001);
            assert!(cue.place.zone == zone && cue.place.at.is_some() == at.is_some() && near, "{settings}: {:?}", cue.place);
        }
        let mut cue = Cue::default();
        settle("align:start", "سلام", &mut cue);
        assert_eq!(cue.place.zone, 3);
    }

    #[test]
    fn places_come_back_from_what_is_written() {
        for zone in 1..=9 {
            for at in [None, Some((0.3, 0.5))] {
                let mut cue = Cue::default();
                settle(settings(Place { zone, at }, 1).trim(), "a", &mut cue);
                let x = cue.place.at.map(|(x, _)| x);
                assert_eq!((cue.place.zone % 3, x), (zone % 3, at.map(|(x, _)| x)), "{zone} {at:?}");
                assert!(at.is_some() || cue.place.zone == zone, "{zone}");
            }
        }
    }

    #[test]
    fn styles_and_notes_are_no_text() {
        let (cue, lost) = one("WEBVTT - a title

STYLE
::cue(.loud), ::cue(b) { color: #102030; font-weight: bold }

NOTE nobody
sees it

name
00:01.000 --> 00:02.000 line:0
<c.loud>a</c><c.yellow.bg_blue>b</c><b>c</b>

NOTE end
");
        let looks: Vec<_> = cue.spans.iter().map(|span| (span.text.as_str(), span.look.bold, span.look.colour)).collect();
        assert_eq!(looks, [("a", true, Some([16, 32, 48])), ("b", false, Some([255, 255, 0])), ("c", true, Some([16, 32, 48]))]);
        assert_eq!(lost, [NOTES, FONTS]);
    }

    #[test]
    fn what_is_written_is_read_as_the_same() {
        let mut cue = Cue { begin: 1, end: 3_600_000, voice: "Ad <Soyad>".into(), ..Cue::default() };
        cue.push("a & <b>\n\u{A0}\n", Look { italic: true, strike: true, colour: Some([1, 2, 3]), ..Look::default() }, None);
        cue.push("c", Look { colour: Some([255, 0, 0]), ..Look::default() }, Some(500));
        let cues = vec![cue];
        let written = write(&Subtitles { cues: cues.clone(), rate: None }, &mut Lost::default());
        assert_eq!(read(&written, &mut Lost::default()).cues, cues, "{written}");
    }
}
