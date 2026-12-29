//! SUB files as MicroDVD has them, which count the pictures of the video, and MPL2 files, which count tenths of a second.

use crate::css;

use super::mend::NO_END;
use super::time::{self, Time};
use super::{Cue, FONTS, LIGHTS, Look, Lost, NOT_READ, Place, Subtitles, VOICES};

/// What most films have, and what players take when nobody tells them.
const USUAL: f64 = 24000.0 / 1001.0;
const TWO: &str = "text stands at the top or at the bottom, also what stood elsewhere";
const SOME_LOOKS: &str = "words that look different within a line look like the rest of it";

/// Two numbers in brackets, and what follows. The second may be missing.
fn numbers(line: &str, [open, close]: [char; 2]) -> Option<(i64, Option<i64>, &str)> {
    let number = |text: &str| -> Option<(Option<i64>, usize)> {
        let inner = text.strip_prefix(open)?;
        let end = inner.find(close).filter(|&end| end < 12)?;
        let digits = inner[..end].trim();
        let number = digits.parse::<i64>().ok().filter(|&number| number >= 0);
        (digits.is_empty() || number.is_some()).then_some((number, end + open.len_utf8() + close.len_utf8()))
    };
    let line = line.trim_start();
    let (begin, length) = number(line)?;
    let rest = &line[length..];
    let (end, length) = number(rest)?;
    Some((begin?, end, &rest[length..]))
}

const FRAMES: [char; 2] = ['{', '}'];
const TENTHS: [char; 2] = ['[', ']'];

pub fn is_line(line: &str) -> bool {
    numbers(line, FRAMES).or_else(|| numbers(line, TENTHS)).is_some()
}

pub fn is_in(text: &str) -> bool {
    text.lines().filter(|line| !line.trim().is_empty()).take(10).any(is_line)
}

/// Programs write shortened numbers for what television has.
fn exact(rate: f64) -> f64 {
    let known = [24000.0 / 1001.0, 30000.0 / 1001.0, 60000.0 / 1001.0, 48000.0 / 1001.0];
    known.into_iter().find(|known| (known - rate).abs() < 0.005).unwrap_or(rate)
}

fn told(rate: f64) -> String {
    let text = format!("{rate:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The first line often says how many pictures a second there are.
fn rate(line: &str) -> Option<f64> {
    let (begin, end, text) = numbers(line, FRAMES)?;
    let rate = text.trim().replace(',', ".").parse::<f64>().ok()?;
    ((0..=1).contains(&begin) && end.is_none_or(|end| end <= 1) && (5.0..=300.0).contains(&rate)).then(|| exact(rate))
}

pub fn read(text: &str, asked: Option<f64>, lost: &mut Lost) -> Subtitles {
    let lines = time::lines(text);
    let first = lines.iter().position(|line| !line.trim().is_empty());
    let own = first.and_then(|first| rate(lines[first]));
    let has_frames = lines.iter().any(|line| numbers(line, FRAMES).is_some());
    if has_frames && own.or(asked).is_none() {
        lost.add(format!("the file does not say how many pictures a second its video has, so {} were taken", told(USUAL)));
    }
    let rate = own.or(asked.map(exact)).unwrap_or(USUAL);
    let mut cues: Vec<Cue> = Vec::new();
    for (number, line) in lines.iter().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
        let found = numbers(line, FRAMES).map(|found| (found, 1000.0 / rate));
        let Some(((begin, end, text), each)) = found.or_else(|| numbers(line, TENTHS).map(|found| (found, 100.0))) else {
            // A line of its own goes on with the one before.
            match cues.last_mut() {
                Some(last) => write_lines(line, last, lost),
                None => lost.add(NOT_READ),
            }
            continue;
        };
        if own.is_some() && Some(number) == first {
            continue;
        }
        let time = |count: i64| (count as f64 * each).round() as Time;
        let mut cue = Cue { begin: time(begin), end: end.map_or(NO_END, time), ..Cue::default() };
        write_lines(text, &mut cue, lost);
        cues.push(cue);
    }
    Subtitles { cues, rate: has_frames.then_some(rate) }
}

/// Reads the text behind the numbers, with what says how it looks.
fn write_lines(text: &str, cue: &mut Cue, lost: &mut Lost) {
    let mut of_all = Look::default();
    for line in text.split('|') {
        let mut look = of_all;
        let mut rest = line;
        while let Some((command, after)) = rest.strip_prefix('{').and_then(|inner| inner.split_once('}')) {
            let Some((name, value)) = command.split_once(':').filter(|(name, _)| name.len() == 1) else { break };
            let is_for_all = name.chars().all(char::is_uppercase);
            match name.to_ascii_lowercase().as_str() {
                "y" => {
                    let has = |mark: char| value.to_lowercase().contains(mark);
                    look = Look {
                        bold: look.bold || has('b'),
                        italic: look.italic || has('i'),
                        underline: look.underline || has('u'),
                        strike: look.strike || has('s'),
                        ..look
                    };
                }
                // Blue, green and red.
                "c" => {
                    let colour = value.trim_start_matches(['$', '#', '&', 'H']);
                    look.colour = css::hex(colour).map(|[b, g, r]| [r, g, b]).and_then(super::ass::unless_white);
                }
                "p" if value.trim() == "0" => cue.place = Place { zone: 8, at: None },
                "p" => {}
                "f" | "s" | "h" | "o" => lost.add(FONTS),
                _ => break,
            }
            if is_for_all {
                of_all = look;
            }
            rest = after;
        }
        // A stroke before a line is an old way to say that it leans.
        if let Some(leaning) = rest.strip_prefix('/') {
            (rest, look.italic) = (leaning, true);
        }
        if !cue.spans.is_empty() {
            cue.push("\n", of_all, None);
        }
        cue.push(rest.trim_end(), look, None);
    }
}

pub fn write(subtitles: &Subtitles, rate: f64, lost: &mut Lost) -> String {
    let rate = exact(rate);
    lost.add("times are kept to one picture of the video");
    let frame = |time: Time| (time as f64 * rate / 1000.0).round() as i64;
    let mut out = format!("{{1}}{{1}}{}\n", told(rate));
    for cue in &subtitles.cues {
        let (begin, end) = (frame(cue.begin), frame(cue.end).max(frame(cue.begin) + 1));
        lost.add_if(!cue.voice.is_empty(), VOICES);
        lost.add_if(cue.spans.iter().any(|span| span.lights.is_some()), LIGHTS);
        let lines: Vec<_> = cue
            .lines()
            .iter()
            .map(|line| (common(line, lost), line.iter().map(|span| span.text.as_str()).collect::<String>()))
            .collect();
        let zone = cue.place.nearest();
        lost.add_if(cue.place.at.is_some() || !matches!(zone, 2 | 8), TWO);
        let place = if zone > 6 { "{P:0}" } else { "" };
        let first = lines[0].0;
        let is_one = lines.iter().all(|(look, text)| *look == first || text.trim().is_empty());
        let text: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(number, (look, text))| {
                let commands = if !is_one {
                    commands(*look, false)
                } else if number == 0 {
                    commands(first, true)
                } else {
                    String::new()
                };
                // The line would lean, or end.
                let text = text.replace('|', "¦");
                format!("{commands}{}{text}", if text.starts_with('/') { "\u{200B}" } else { "" })
            })
            .collect();
        out += &format!("{{{begin}}}{{{end}}}{place}{}\n", text.join("|"));
    }
    out
}

/// How most of a line looks.
fn common(line: &[super::Span], lost: &mut Lost) -> Look {
    let written = || line.iter().filter(|span| !span.text.trim().is_empty());
    let Some(longest) = written().max_by_key(|span| span.text.chars().count()) else { return Look::default() };
    lost.add_if(written().any(|span| span.look != longest.look), SOME_LOOKS);
    longest.look
}

fn commands(look: Look, is_for_all: bool) -> String {
    let case = |name: &str| if is_for_all { name.to_uppercase() } else { name.to_owned() };
    let marks = [(look.bold, "b"), (look.italic, "i"), (look.underline, "u"), (look.strike, "s")];
    let marks: Vec<_> = marks.into_iter().filter(|(is, _)| *is).map(|(_, mark)| mark).collect();
    let mut out = String::new();
    if !marks.is_empty() {
        out += &format!("{{{}:{}}}", case("y"), marks.join(","));
    }
    if let Some([r, g, b]) = look.colour {
        out += &format!("{{{}:${b:02X}{g:02X}{r:02X}}}", case("c"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_become_times() {
        let read = |text: &str, rate| {
            let mut lost = Lost::default();
            let cues = read(text, rate, &mut lost).cues;
            (cues.iter().map(|cue| (cue.begin, cue.end, cue.text())).collect::<Vec<_>>(), lost.0.len())
        };
        assert_eq!(
            read("{1}{1}25\n{25}{50}a|b\n{75}{}c", Some(30.0)),
            (vec![(1000, 2000, "a\nb".into()), (3000, NO_END, "c".into())], 0)
        );
        assert_eq!(read("{50}{100}a", Some(50.0)), (vec![(1000, 2000, "a".into())], 0));
        assert_eq!(read("{24}{48}a", None), (vec![(1001, 2002, "a".into())], 1));
        assert_eq!(read("[10][25]/a|b", None), (vec![(1000, 2500, "a\nb".into())], 0));
        assert_eq!(read("{1}{1}23,976\n{24000}{24024}a", None).0[0].0, 1_001_000);
    }

    #[test]
    fn commands_hold_for_their_line_or_for_all() {
        let mut cue = Cue::default();
        write_lines("{Y:i}{c:$0000FF}a|{y:b}b{x}|/c", &mut cue, &mut Lost::default());
        let looks: Vec<_> = cue
            .lines()
            .iter()
            .map(|line| (line[0].text.clone(), line[0].look.bold, line[0].look.italic, line[0].look.colour))
            .collect();
        assert_eq!(
            looks,
            [("a".into(), false, true, Some([255, 0, 0])), ("b{x}".into(), true, true, None), ("c".into(), false, true, None)]
        );
    }

    #[test]
    fn what_is_written_is_read_as_the_same() {
        let mut cue = Cue { begin: 1000, end: 2000, place: Place { zone: 8, at: None }, ..Cue::default() };
        let leaning = Look { italic: true, ..Look::default() };
        cue.push("a\nb", leaning, None);
        let mut other = Cue { begin: 3000, end: 4000, ..Cue::default() };
        other.push("a", Look { colour: Some([1, 2, 3]), ..leaning }, None);
        other.push("\nb", Look::default(), None);
        let cues = vec![cue, other];
        let written = write(&Subtitles { cues: cues.clone(), rate: None }, 25.0, &mut Lost::default());
        assert_eq!(read(&written, None, &mut Lost::default()), Subtitles { cues, rate: Some(25.0) }, "{written}");
    }
}
