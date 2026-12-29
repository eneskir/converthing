//! SRT files: a number, a line with the times, and the text up to the next of these.

use super::markup::{self, Habit, Part, Styles};
use super::mend::NO_END;
use super::time::{self, Time};
use super::{Cue, LIGHTS, Lost, NINE, NOT_READ, PLACES, Subtitles, VOICES};

/// A line with two times and what stands behind them.
pub struct Timing<'a> {
    /// Nothing when it cannot be read.
    pub begin: Option<Time>,
    pub end: Option<Time>,
    pub rest: &'a str,
}

const ARROWS: [&str; 6] = ["-->", "->", "- ->", "-- >", "—>", "–>"];

/// Reads such a line, however its arrow and its times are written.
pub fn timing(line: &str) -> Option<Timing<'_>> {
    let (before, after) = ARROWS.iter().find_map(|arrow| line.split_once(arrow))?;
    let begin = time::read(before.trim_start_matches('\u{FEFF}')).filter(|(_, rest)| rest.trim().trim_matches('-').is_empty());
    let end = time::read(after);
    // Text can have an arrow too.
    let is_broken =
        || end.is_some() && before.contains(':') && before.trim_start().starts_with(|sign: char| sign.is_ascii_digit());
    if begin.is_none() && !is_broken() {
        return None;
    }
    Some(Timing {
        begin: begin.map(|(time, _)| time),
        end: end.map(|(time, _)| time),
        rest: end.map_or("", |(_, rest)| rest).trim(),
    })
}

pub fn is_timing(line: &str) -> bool {
    line.contains("-->") && timing(line).is_some_and(|timing| timing.begin.is_some() && timing.end.is_some())
}

/// The lines of one subtitle, without its number.
pub struct Block<'a> {
    pub timing: Timing<'a>,
    /// What stands above the times.
    pub name: &'a str,
    pub lines: Vec<&'a str>,
}

/// Cuts the lines at those with times. What stands before the first comes too.
pub fn blocks<'a>(lines: &[&'a str]) -> (Vec<&'a str>, Vec<Block<'a>>) {
    let is_blank = |at: usize| lines[at].trim().is_empty();
    let number = |at: usize| lines[at].trim().trim_start_matches('\u{FEFF}').parse::<u32>().ok();
    let timings: Vec<_> = lines.iter().enumerate().filter_map(|(at, line)| Some((at, timing(line)?))).collect();
    let is_numbered = timings.iter().filter(|(at, _)| *at > 0 && number(at - 1).is_some()).count() * 2 > timings.len();
    let mut starts = Vec::new();
    let mut before = None;
    let mut floor = 0;
    for &(at, _) in &timings {
        let own =
            |at: usize| at >= floor && number(at).is_some_and(|number| is_numbered || before == Some(number - number.min(1)));
        let stands_alone = |at: usize| at == floor || is_blank(at - 1);
        let start = if at > floor && !is_blank(at - 1) && (stands_alone(at - 1) || own(at - 1)) {
            at - 1
        } else if at > floor + 1 && is_blank(at - 1) && stands_alone(at - 2) && own(at - 2) {
            at - 2
        } else {
            at
        };
        before = number(start).or(before.map(|before: u32| before.saturating_add(1)));
        starts.push(start);
        floor = at + 1;
    }
    let first = starts.first().copied().unwrap_or(lines.len());
    let ends: Vec<_> = starts.iter().skip(1).copied().chain([lines.len()]).collect();
    let blocks = timings.into_iter().zip(starts).zip(ends).map(|(((at, timing), start), end)| {
        let name = if start < at { lines[start].trim() } else { "" };
        Block { timing, name, lines: lines[at + 1..end].to_vec() }
    });
    (lines[..first].to_vec(), blocks.collect())
}

/// A cue without its text. A begin that cannot be read is taken to be where the one before ended.
pub fn cue(timing: &Timing, cues: &[Cue]) -> Cue {
    let begin = timing.begin.unwrap_or_else(|| cues.last().map_or(0, |last| last.end.max(last.begin)));
    Cue { begin, end: timing.end.unwrap_or(NO_END), ..Cue::default() }
}

pub fn read(text: &str, lost: &mut Lost) -> Subtitles {
    let lines = time::lines(text);
    let (first, blocks) = blocks(&lines);
    lost.add_if(first.iter().any(|line| !line.trim().is_empty()), NOT_READ);
    let mut cues: Vec<Cue> = Vec::new();
    for block in blocks {
        let mut cue = cue(&block.timing, &cues);
        let rest = block.timing.rest;
        // Some programs write places here, some the settings of VTT files; other words slid up from the next line.
        let is_setting = |word: &str| word.split_once(':').is_some_and(|(name, value)| !name.is_empty() && !value.is_empty());
        let mut text = block.lines.iter().map(|line| line.trim_end()).collect::<Vec<_>>().join("\n");
        if rest.split_whitespace().all(is_setting) {
            lost.add_if(rest.contains("X1:"), PLACES);
            super::vtt::settle(rest, "", &mut cue);
        } else {
            text = format!("{rest}\n{text}");
        }
        markup::read(text.trim(), Habit::Srt, &Styles::default(), &mut cue, lost);
        cues.push(cue);
    }
    Subtitles { cues, rate: None }
}

pub fn write(subtitles: &Subtitles, lost: &mut Lost) -> String {
    let mut out = String::new();
    for (number, cue) in subtitles.cues.iter().enumerate() {
        let [begin, end] = [cue.begin, cue.end].map(|time| time::written(time, 2, 3, ','));
        let zone = cue.place.nearest();
        let place = if zone == 2 { String::new() } else { format!("{{\\an{zone}}}") };
        lost.add_if(cue.place.at.is_some(), NINE);
        lost.add_if(!cue.voice.is_empty(), VOICES);
        lost.add_if(cue.spans.iter().any(|span| span.lights.is_some()), LIGHTS);
        let text = markup::write(&cue.spans, tags, markup::for_srt, |_| String::new());
        out += &format!("{}\n{begin} --> {end}\n{place}{text}\n\n", number + 1);
    }
    out
}

fn tags(part: Part) -> (String, String) {
    let (open, close) = match part {
        Part::Colour([r, g, b]) => return (format!("<font color=\"#{r:02x}{g:02x}{b:02x}\">"), "</font>".into()),
        Part::Bold => ("<b>", "</b>"),
        Part::Italic => ("<i>", "</i>"),
        Part::Underline => ("<u>", "</u>"),
        Part::Strike => ("<s>", "</s>"),
    };
    (open.into(), close.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(text: &str) -> Vec<(Time, Time, String)> {
        let cues = read(text, &mut Lost::default()).cues;
        cues.into_iter().map(|cue| (cue.begin, cue.end, cue.text())).collect()
    }

    #[test]
    fn damaged_files_are_read_to_the_end() {
        let whole = "1\n00:00:01,000 --> 00:00:02,000\na\n\n2\n00:00:03,000 --> 00:00:04,000\nb\nc\n\n3\n00:00:05,000 --> 00:00:06,000\n1984\n";
        let meant = [(1000, 2000, "a".into()), (3000, 4000, "b\nc".into()), (5000, 6000, "1984".into())];
        for (name, damaged) in [
            ("nothing", whole.to_owned()),
            ("no empty lines", whole.replace("\n\n", "\n")),
            ("wrong numbers", whole.replace("\n2\n", "\n7\n").replace("\n3\n", "\n7\n")),
            ("no numbers", whole.replace("1\n00", "00").replace("2\n00", "00").replace("3\n00", "00")),
            ("a number apart", whole.replace("2\n00:00:03", "2\n\n00:00:03")),
            ("lines apart", whole.replace('\n', "\n\n")),
            ("other signs", whole.replace(',', ".").replace("-->", "->")),
            ("spaces", whole.replace(':', ": ").replace(" --> ", "-->")),
            ("text beside the times", whole.replace("00:00:02,000\n", "00:00:02,000 ")),
            ("a line first", format!("made by hand\n\n{whole}")),
        ] {
            assert_eq!(told(&damaged), meant, "{name}");
        }
    }

    #[test]
    fn numbers_that_are_text_stay_text() {
        assert_eq!(
            told("00:00:01,000 --> 00:00:02,000\na\n1984\n\n00:00:03,000 --> 00:00:04,000\n12\n")[0].2,
            "a\n1984\n\n".trim()
        );
        let text = "1\n00:00:01,000 --> 00:00:02,000\n\n2\n00:00:03,000 --> 00:00:04,000\nb --> c\n1 -> 2\n";
        assert_eq!(told(text), [(1000, 2000, String::new()), (3000, 4000, "b --> c\n1 -> 2".into())]);
    }

    #[test]
    fn half_a_line_of_times_is_better_than_none() {
        let text = "1\n00:00:01,000 -->\na\n\n2\n00:0x:03,000 --> 00:00:04,000\nb\n";
        assert_eq!(told(text), [(1000, NO_END, "a".into()), (1000, 4000, "b".into())]);
    }
}
