//! The kinds that have little but times and words: SBV files of YouTube, and SUB files as SubViewer has them.

use crate::kind::Kind;

use super::mend::NO_END;
use super::time::{self, Time};
use super::{Cue, Lost, NOT_READ, NOTES, Subtitles, VOICES};

/// Two times with a comma between them and nothing else.
fn timing(line: &str) -> Option<(Time, Time)> {
    let half = |text: &str| -> Option<(Time, usize)> {
        let dot = text.find('.')?;
        let digits = text[dot + 1..].bytes().take_while(u8::is_ascii_digit).count();
        let (time, _) = time::read(&text[..dot + 1 + digits])?;
        Some((time, dot + 1 + digits))
    };
    let line = line.trim();
    if !line.starts_with(|sign: char| sign.is_ascii_digit()) {
        return None;
    }
    let (begin, length) = half(line)?;
    let rest = line[length..].trim_start().strip_prefix(',')?.trim_start();
    let (end, length) = half(rest)?;
    rest[length..].is_empty().then_some((begin, end))
}

pub fn is_timing(line: &str) -> bool {
    timing(line).is_some()
}

/// SubViewer tells hundredths, YouTube thousandths.
pub fn kind(line: &str) -> Option<Kind> {
    let digits = line.trim().rsplit('.').next()?.len();
    Some(if digits == 3 { Kind::Sbv } else { Kind::Sub })
}

/// The first SubViewer has a time in brackets before a text, and another one after it.
fn alone(line: &str) -> Option<Time> {
    let inner = line.trim().strip_prefix('[')?.strip_suffix(']')?;
    time::read(inner).filter(|(_, rest)| rest.trim().is_empty()).map(|(time, _)| time)
}

pub fn read(text: &str, lost: &mut Lost) -> Subtitles {
    let lines = time::lines(text);
    let mut cues: Vec<Cue> = Vec::new();
    let mut texts: Vec<Vec<&str>> = Vec::new();
    let mut is_open = false;
    for line in lines {
        if let Some((begin, end)) = timing(line) {
            cues.push(Cue { begin, end, ..Cue::default() });
            texts.push(Vec::new());
            is_open = true;
        } else if let Some(time) = alone(line) {
            if let Some(last) = cues.last_mut().filter(|last| last.end == NO_END) {
                last.end = time;
            }
            cues.push(Cue { begin: time, end: NO_END, ..Cue::default() });
            texts.push(Vec::new());
            is_open = true;
        } else if line.trim_start().starts_with('[')
            && !line.contains("[br]")
            && (cues.is_empty() || line.trim() == "[END SUBTITLE]")
        {
            // What the file says of itself: its title, its author, how its letters look.
            let said = line.split_once(']').is_some_and(|(_, value)| !value.trim().is_empty());
            lost.add_if(said && !line.starts_with("[COLF]"), NOTES);
        } else if is_open {
            if let Some(lines) = texts.last_mut() {
                lines.push(line);
            }
        } else {
            lost.add_if(!line.trim().is_empty(), NOT_READ);
        }
    }
    for (cue, lines) in cues.iter_mut().zip(texts) {
        let text = lines.join("\n").replace("[br]", "\n").replace("[BR]", "\n");
        super::markup::read(text.trim(), super::markup::Habit::Srt, &Default::default(), cue, lost);
    }
    Subtitles { cues, rate: None }
}

fn plain(cue: &Cue, lost: &mut Lost) -> String {
    lost.add_if(!cue.voice.is_empty(), VOICES);
    let text = cue.text();
    let lines: Vec<_> = text.lines().map(str::trim_end).filter(|line| !line.trim().is_empty()).collect();
    lines.join("\n")
}

pub fn write_sbv(subtitles: &Subtitles, lost: &mut Lost) -> String {
    super::tell_plain(&subtitles.cues, lost);
    let mut out = String::new();
    for cue in &subtitles.cues {
        let [begin, end] = [cue.begin, cue.end].map(|time| time::written(time, 1, 3, '.'));
        out += &format!("{begin},{end}\n{}\n\n", plain(cue, lost));
    }
    out
}

pub fn write_viewer(subtitles: &Subtitles, lost: &mut Lost) -> String {
    super::tell_plain(&subtitles.cues, lost);
    lost.add_if(subtitles.cues.iter().any(|cue| cue.begin % 10 != 0 || cue.end % 10 != 0), super::HUNDREDTHS);
    let mut out = String::from(
        "[INFORMATION]\n[TITLE]\n[AUTHOR]\n[SOURCE]\n[FILEPATH]\n[DELAY]0\n[CD TRACK]0\n[COMMENT]\n[END INFORMATION]\n[SUBTITLE]\n[COLF]&HFFFFFF,[STYLE]bd,[SIZE]18,[FONT]Arial\n",
    );
    for cue in &subtitles.cues {
        let [begin, end] = [cue.begin, cue.end].map(|time| time::written(time, 2, 2, '.'));
        out += &format!("{begin},{end}\n{}\n\n", plain(cue, lost).replace('\n', "[br]"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(text: &str) -> Vec<(Time, Time, String)> {
        let cues = read(text, &mut Lost::default()).cues;
        cues.into_iter().map(|cue| (cue.begin, cue.end, cue.text())).collect()
    }

    #[test]
    fn times_and_words_are_read() {
        let meant = [(1000, 2500, "a\nb".to_owned()), (3000, 4000, "[c] 1,2".to_owned())];
        assert_eq!(told("0:00:01.000,0:00:02.500\na\nb\n\n0:00:03.000,0:00:04.000\n[c] 1,2\n"), meant);
        assert_eq!(
            told("[INFORMATION]\n[TITLE]x\n[SUBTITLE]\n00:00:01.00,00:00:02.50\na[br]b\n\n00:00:03.00,00:00:04.00\n[c] 1,2\n"),
            meant
        );
        assert_eq!(
            told("[00:00:01]\na\n[00:00:03]\n\n[00:00:05]\nb\n"),
            [(1000, 3000, "a".into()), (3000, 5000, String::new()), (5000, NO_END, "b".into())]
        );
    }

    #[test]
    fn what_is_written_is_read_as_the_same() {
        let mut cue = Cue { begin: 1230, end: 4560, ..Cue::default() };
        cue.push("a\n[b]", Default::default(), None);
        let subtitles = Subtitles { cues: vec![cue], rate: None };
        assert_eq!(read(&write_sbv(&subtitles, &mut Lost::default()), &mut Lost::default()).cues, subtitles.cues);
        assert_eq!(read(&write_viewer(&subtitles, &mut Lost::default()), &mut Lost::default()).cues, subtitles.cues);
    }
}
