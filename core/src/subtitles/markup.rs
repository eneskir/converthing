//! Text with tags between it, as SRT files have it by habit and VTT files by their standard.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::{css, html};

use super::ass::{self, Screen};
use super::time;
use super::{Cue, FONTS, Look, Lost, Span, VOICES};

/// Programs that see no letter where a tag would begin show it as text.
const APART: char = '\u{200B}';

/// What a tag changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Change {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub colour: Option<[u8; 3]>,
}

impl Change {
    pub fn with(self, later: Self) -> Self {
        Self {
            bold: later.bold.or(self.bold),
            italic: later.italic.or(self.italic),
            underline: later.underline.or(self.underline),
            strike: later.strike.or(self.strike),
            colour: later.colour.or(self.colour),
        }
    }

    pub fn of(self, look: Look) -> Look {
        Look {
            bold: self.bold.unwrap_or(look.bold),
            italic: self.italic.unwrap_or(look.italic),
            underline: self.underline.unwrap_or(look.underline),
            strike: self.strike.unwrap_or(look.strike),
            colour: self.colour.map_or(look.colour, ass::unless_white),
        }
    }
}

/// How a file says that its tags and classes look.
#[derive(Default)]
pub struct Styles {
    /// By `b`, `.class`, `[voice="Name"]`, or nothing for all of it.
    pub known: HashMap<String, Change>,
}

impl Styles {
    fn of(&self, name: &str) -> Change {
        self.known.get(name).copied().unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Habit {
    /// What is no tag that players know is text.
    Srt,
    /// What is no tag of the standard is nothing.
    Vtt,
}

struct Tag<'a> {
    name: String,
    /// What stands behind the name.
    rest: &'a str,
    closes: bool,
}

const KNOWN: [&str; 14] = ["b", "i", "u", "s", "em", "strong", "strike", "font", "br", "c", "v", "lang", "ruby", "rt"];

impl<'a> Tag<'a> {
    /// The tag at the beginning of the text, and how long it is.
    fn at(text: &'a str, habit: Habit) -> Option<(Self, usize)> {
        const LONGEST: usize = 400;
        let inner = text.strip_prefix('<')?;
        let end = inner.find(['>', '<']).filter(|&end| end < LONGEST);
        let inner = match end {
            Some(end) if inner[end..].starts_with('>') => &inner[..end],
            _ => return None,
        };
        let length = inner.len() + 2;
        let word = inner.trim();
        let (word, closes) = word.strip_prefix('/').map_or((word, false), |word| (word.trim_start(), true));
        let name = word.split(|sign: char| !sign.is_ascii_alphanumeric()).next().unwrap_or("").to_ascii_lowercase();
        let rest = &word[name.len()..];
        let is_time = !closes && time::read(word).is_some_and(|(_, rest)| rest.is_empty());
        // Programs that translate leave spaces in tags, and people write about numbers with the same signs.
        let is_closed = || text[length..].replace(' ', "").to_ascii_lowercase().contains(&format!("</{name}>"));
        let is_apart = inner.starts_with(' ') && !closes && !is_closed();
        let is_known = KNOWN.contains(&name.as_str()) && !rest.starts_with(['-', ',', '\'']) && !is_apart || is_time;
        // In front of a space it is a sign that a program forgot to write as a word.
        (is_known || habit == Habit::Vtt && !inner.starts_with(' ')).then_some((
            Self { name: if is_time { String::new() } else { name }, rest: if is_time { word } else { rest }, closes },
            length,
        ))
    }

    fn change(&self, styles: &Styles, lost: &mut Lost) -> Change {
        let yes = Some(true);
        let own = match self.name.as_str() {
            "b" | "strong" => Change { bold: yes, ..Change::default() },
            "i" | "em" => Change { italic: yes, ..Change::default() },
            "u" => Change { underline: yes, ..Change::default() },
            "s" | "strike" => Change { strike: yes, ..Change::default() },
            "font" => {
                lost.add_if(attribute(self.rest, "face").or(attribute(self.rest, "size")).is_some(), FONTS);
                let colour = attribute(self.rest, "color").and_then(|text| css::plain(text).or_else(|| css::hex(text)));
                Change { colour, ..Change::default() }
            }
            _ => Change::default(),
        };
        let mut change = own.with(styles.of(&self.name));
        if self.rest.starts_with('.') {
            let classes = self.rest.split_whitespace().next().unwrap_or("");
            for class in classes.split('.').filter(|class| !class.is_empty()) {
                let usual = css::plain(class).filter(|_| USUAL.contains(&class)).filter(|_| self.name == "c");
                change = change.with(Change { colour: usual, ..Change::default() });
                change = change.with(styles.of(&format!(".{class}")));
                lost.add_if(class.starts_with("bg_"), FONTS);
            }
        }
        change
    }
}

/// The colours that the standard of VTT gives names.
const USUAL: [&str; 8] = ["white", "lime", "cyan", "red", "yellow", "magenta", "blue", "black"];

fn attribute<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = text;
    while let Some(at) = rest.find('=') {
        let (before, after) = (rest[..at].trim_end(), rest[at + 1..].trim_start());
        let quote = after.chars().next().filter(|sign| "\"'".contains(*sign));
        let (value, next) = match quote {
            Some(quote) => after[1..].split_once(quote).unwrap_or((&after[1..], "")),
            None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        let word = before.rsplit(char::is_whitespace).next().unwrap_or("");
        if word.eq_ignore_ascii_case(name) {
            return Some(value.trim());
        }
        rest = next;
    }
    None
}

/// The sign that a name between `&` and `;` stands for, and how long that is. Without the semicolon it is a word like any other.
fn entity(text: &str) -> Option<(Cow<'static, str>, usize)> {
    let (sign, length) = html::entity(text.strip_prefix('&')?, true)?;
    (text[..=length].ends_with(';') && !sign.contains(char::is_control)).then_some((sign, length + 1))
}

fn without_entities(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out += &rest[..at];
        let (sign, length) = entity(&rest[at..]).unwrap_or(("&".into(), 1));
        out += &sign;
        rest = &rest[at + length..];
    }
    out + rest
}

/// Reads the text of one cue into it.
pub fn read(text: &str, habit: Habit, styles: &Styles, cue: &mut Cue, lost: &mut Lost) {
    let mut open: Vec<(String, Change)> = Vec::new();
    let mut base = styles.of("").of(Look::default());
    let mut lights = None;
    let mut rest = text;
    while let Some(sign) = rest.chars().next() {
        let look = open.iter().fold(Change::default(), |all, (_, change)| all.with(*change)).of(base);
        let mut length = sign.len_utf8();
        match sign {
            '<' if let Some((tag, long)) = Tag::at(rest, habit) => {
                length = long;
                match (tag.name.as_str(), tag.closes) {
                    ("", false) => lights = time::read(tag.rest).map(|(time, _)| time).filter(|&time| time > cue.begin),
                    ("br", _) => cue.push("\n", look, lights),
                    ("rt", closes) => cue.push(if closes { "）" } else { "（" }, look, lights),
                    (name, true) => {
                        if let Some(at) = open.iter().rposition(|(known, _)| known == name) {
                            open.remove(at);
                        }
                    }
                    (name, false) => {
                        let mut change = tag.change(styles, lost);
                        if name == "v" {
                            let voice = tag.rest.split_once(char::is_whitespace).map_or("", |(_, voice)| voice.trim());
                            let voice = without_entities(voice);
                            change = change.with(styles.of(&format!("[voice=\"{voice}\"]")));
                            lost.add_if(!cue.voice.is_empty() && cue.voice != voice, VOICES);
                            if cue.voice.is_empty() {
                                cue.voice = voice;
                            }
                        }
                        open.push((name.to_owned(), change));
                    }
                }
            }
            '<' if rest[1..].starts_with(APART) => {
                cue.push("<", look, lights);
                length += APART.len_utf8();
            }
            '<' if habit == Habit::Vtt && !rest[1..].starts_with(' ') => break,
            '&' if let Some((sign, long)) = entity(rest) => {
                cue.push(&sign, look, lights);
                length = long;
            }
            '{' if habit == Habit::Srt
                && let Some(end) = braced(rest) =>
            {
                ass::override_look(&rest[1..end], &mut base, &mut cue.place, Screen::USUAL, lost);
                length = end + 1;
            }
            _ => {
                let end = rest[length..].find(['<', '&', '{']).map_or(rest.len(), |end| length + end);
                cue.push(&rest[..end], look, lights);
                length = end;
            }
        }
        rest = &rest[length..];
    }
}

/// Where a pair of braces ends that players take for a command of ASS files.
fn braced(text: &str) -> Option<usize> {
    text.starts_with("{\\").then(|| text.find('}')).flatten()
}

/// One thing by which text can look other than usual.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Colour([u8; 3]),
    Bold,
    Italic,
    Underline,
    Strike,
}

fn parts(look: Look) -> Vec<Part> {
    let flags =
        [(look.bold, Part::Bold), (look.italic, Part::Italic), (look.underline, Part::Underline), (look.strike, Part::Strike)];
    look.colour.map(Part::Colour).into_iter().chain(flags.into_iter().filter(|(is, _)| *is).map(|(_, part)| part)).collect()
}

/// The text of a cue with a pair of tags around everything that looks other than usual. `lit` is what stands before a word that
/// lights up later.
pub fn write(
    spans: &[Span],
    tags: impl Fn(Part) -> (String, String),
    escape: impl Fn(&str) -> String,
    lit: impl Fn(time::Time) -> String,
) -> String {
    let mut out = String::new();
    let mut open: Vec<Part> = Vec::new();
    let mut lights = None;
    for span in spans {
        let wanted = parts(span.look);
        while open.iter().any(|part| !wanted.contains(part)) {
            if let Some(part) = open.pop() {
                out += &tags(part).1;
            }
        }
        if let Some(time) = span.lights.filter(|_| span.lights != lights) {
            out += &lit(time);
        }
        lights = span.lights;
        for part in wanted {
            if !open.contains(&part) {
                out += &tags(part).0;
                open.push(part);
            }
        }
        out += &escape(&span.text);
    }
    while let Some(part) = open.pop() {
        out += &tags(part).1;
    }
    // An empty line would end the subtitle; one with a space that is not broken does not.
    while out.contains("\n\n") {
        out = out.replace("\n\n", "\n\u{A0}\n");
    }
    out
}

/// Text that no player takes for a tag.
pub fn for_srt(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['<', '{', '>']) {
        let (before, from) = rest.split_at(at);
        out += before;
        let is_taken = Tag::at(from, Habit::Srt).is_some() || braced(from).is_some();
        if from.starts_with('>') && out.ends_with("--") {
            out.push(APART);
        }
        out += &from[..1];
        if is_taken {
            out.push(APART);
        }
        rest = &from[1..];
    }
    out + rest
}

pub fn for_vtt(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(text: &str, habit: Habit) -> Cue {
        let mut cue = Cue::default();
        read(text, habit, &Styles::default(), &mut cue, &mut Lost::default());
        cue
    }

    fn told(text: &str) -> String {
        let name = |part| match part {
            Part::Colour([r, g, b]) => (format!("[{r},{g},{b}]"), "[/]".into()),
            other => (format!("[{other:?}]"), format!("[/{other:?}]")),
        };
        write(&cue(text, Habit::Srt).spans, name, str::to_owned, |time| format!("[{time}]"))
    }

    #[test]
    fn tags_are_read_as_players_read_them() {
        for (text, meant) in [
            ("<i>a</i>\n<i>b</i>", "[Italic]a[/Italic]\n[Italic]b[/Italic]"),
            ("<b>a<i>b</b>c</i>", "[Bold]a[Italic]b[/Italic][/Bold][Italic]c[/Italic]"),
            ("<I>a", "[Italic]a[/Italic]"),
            ("< i >a< / i >", "[Italic]a[/Italic]"),
            ("a</i> b", "a b"),
            ("I <3 you, a < b > c, <me>", "I <3 you, a < b > c, <me>"),
            ("<font color=\"#FF0000\" size=3>a</font>", "[255,0,0]a[/]"),
            ("<FONT COLOR='yellow'>a<font color=00ff00>b</font>c</font>", "[255,255,0]a[/][0,255,0]b[/][255,255,0]c[/]"),
            ("a<br>b<br />c", "a\nb\nc"),
            ("Q&amp;A &lt;b&gt; &#39;x&#x27; &nope; & co", "Q&A <b> 'x' &nope; & co"),
            ("{\\i1}a{\\i0}b", "[Italic]a[/Italic]b"),
            ("{a} {", "{a} {"),
            ("a\n\n\nb", "a\n\u{A0}\n\u{A0}\nb"),
            ("<00:00:01.500>a", "[1500]a"),
        ] {
            assert_eq!(told(text), meant, "{text}");
        }
    }

    #[test]
    fn what_only_looks_like_a_tag_stays_text() {
        for text in ["<i>", "a <b", "{\\an8} b", "1 --> 2", "<font color=red>", "x > y < z {}"] {
            let written = for_srt(text);
            let plain = cue(&written, Habit::Srt).text().replace(APART, "");
            assert_eq!(plain, text);
        }
    }

    #[test]
    fn a_damaged_tag_of_a_vtt_ends_the_text() {
        assert_eq!(cue("a <foo>b</foo> <b", Habit::Vtt).text(), "a b ");
        let spoken = cue("<v.loud Ad Soyad>Merhaba</v>", Habit::Vtt);
        assert_eq!((spoken.voice.as_str(), spoken.text().as_str()), ("Ad Soyad", "Merhaba"));
    }
}
