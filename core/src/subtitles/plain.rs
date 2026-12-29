//! The words of subtitles as a text to be read, without times.

use super::time::Time;
use super::{Cue, LIGHTS, Lost, Subtitles};

/// A silence of so many thousandths of a second begins a new part.
const SILENCE: Time = 4000;

pub fn write(subtitles: &Subtitles, lost: &mut Lost) -> String {
    super::tell_plain(&subtitles.cues, lost);
    lost.0.retain(|what| what != super::PLACES && what != LIGHTS);
    let mut out = String::new();
    let mut last: Option<&Cue> = None;
    let mut before = String::new();
    for cue in &subtitles.cues {
        let lines = sentences(cue);
        let Some(first) = lines.first() else { continue };
        let is_new = last.is_none_or(|last| cue.begin - last.end >= SILENCE);
        let speaks = last.is_none_or(|last| last.voice != cue.voice);
        if is_new && last.is_some() {
            out += "\n\n";
        } else if last.is_some() {
            let goes_on = !speaks && !ends(&before) && first.starts_with(|sign: char| sign.is_lowercase() && !is_eastern(sign));
            out += if goes_on { " " } else { "\n" };
        }
        if speaks && !cue.voice.is_empty() {
            out += &format!("{}: ", cue.voice);
        }
        out += &lines.join("\n");
        before = lines.last().cloned().unwrap_or_default();
        last = Some(cue);
    }
    out
}

/// The lines of a cue as one, except where another person begins to speak.
fn sentences(cue: &Cue) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for line in cue.text().lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            continue;
        }
        let speaks = line.starts_with(['-', '–', '—', '‐', '♪', '♫']);
        match all.last_mut() {
            Some(last) if !speaks => {
                let is_close = last.ends_with(is_eastern) && line.starts_with(is_eastern);
                last.push_str(if is_close { "" } else { " " });
                last.push_str(&line);
            }
            _ => all.push(line),
        }
    }
    all
}

fn ends(text: &str) -> bool {
    text.trim_end_matches(['"', '”', '’', '»', ')', '\'']).ends_with(['.', '!', '?', '…', '。', '！', '？', '♪', '♫', ':', '؟'])
}

/// Written without spaces between the words.
fn is_eastern(sign: char) -> bool {
    matches!(sign, '\u{2E80}'..='\u{A4CF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}' | '\u{20000}'..='\u{3FFFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_go_on_from_one_subtitle_to_the_next() {
        let mut cues = Vec::new();
        for (begin, voice, text) in [
            (0, "", "I was going\nto say"),
            (1000, "", "that it rains."),
            (2000, "", "- Yes.\n- No."),
            (3000, "", "Çok geç\noldu"),
            (4000, "", "ışıkları kapat"),
            (9000, "", "他去了\n什么地方"),
            (10000, "", "我不知道"),
            (11000, "Ad", "Hello"),
            (12000, "Ad", "there"),
            (13000, "Soyad", "yes"),
        ] {
            let mut cue = Cue { begin, end: begin + 900, voice: voice.into(), ..Cue::default() };
            cue.push(text, Default::default(), None);
            cues.push(cue);
        }
        let text = write(&Subtitles { cues, rate: None }, &mut Lost::default());
        let meant = "I was going to say that it rains.\n- Yes.\n- No.\nÇok geç oldu ışıkları kapat\n\n他去了什么地方\n我不知道\nAd: Hello there\nSoyad: yes";
        assert_eq!(text, meant);
    }
}
