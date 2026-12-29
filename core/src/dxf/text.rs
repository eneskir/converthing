//! The words of a DXF file, with the signs in them that change how they look.

use crate::vector::Color;

use super::{Style, tone};

/// Words that look the same.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub look: Look,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub family: String,
    pub is_bold: bool,
    pub is_slanted: bool,
    pub is_underlined: bool,
    /// How high a capital letter is, in the numbers of the drawing.
    pub height: f64,
    /// How much wider than usual.
    pub wide: f64,
    /// Another one than that of the whole text.
    pub color: Option<Color>,
}

impl Look {
    pub fn of(style: &Style, height: f64) -> Self {
        Self {
            family: style.family.clone(),
            is_bold: style.is_bold,
            is_slanted: style.is_slanted,
            is_underlined: false,
            height,
            wide: style.wide,
            color: None,
        }
    }
}

/// How high capital letters are in the fonts that most people have, in parts of the size.
pub const CAPITAL: f64 = 0.716;

/// About how wide a text is. The letters of Arial, in thousandths of its size, from the space on.
pub fn width(run: &Run) -> f64 {
    #[rustfmt::skip]
    const WIDE: [u16; 95] = [
        278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556,
        556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778,
        667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556,
        556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
    ];
    let one = |letter: char| match letter {
        ' '..='~' => WIDE[letter as usize - 32],
        letter if u32::from(letter) > 0x2E80 => 1000,
        _ => 600,
    };
    let sum: u32 = run.text.chars().map(|letter| u32::from(one(letter))).sum();
    f64::from(sum) / 1000.0 * run.look.height / CAPITAL * run.look.wide
}

/// A single line, in which `%%c` and such stand for signs.
pub fn line(text: &str, look: &Look) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut look = look.clone();
    let mut held = String::new();
    let text = numbered(text);
    let mut rest = text.as_str();
    while let Some(letter) = rest.chars().next() {
        let after = &rest[letter.len_utf8()..];
        let Some(sign) = rest.strip_prefix("%%").filter(|sign| !sign.is_empty()) else {
            held.push(letter);
            rest = after;
            continue;
        };
        let digits = sign.bytes().take(3).take_while(u8::is_ascii_digit).count();
        if digits == 3 {
            held.extend(sign[..3].parse().ok().and_then(char::from_u32));
            rest = &sign[3..];
            continue;
        }
        let one = sign.chars().next().unwrap_or(' ');
        match one.to_ascii_lowercase() {
            'c' => held.push('Ø'),
            'd' => held.push('°'),
            'p' => held.push('±'),
            '%' => held.push('%'),
            'u' => {
                end(&mut runs, &mut held, &look);
                look.is_underlined = !look.is_underlined;
            }
            // A line above or through the words.
            'o' | 'k' => {}
            // Some write the sign with one too few.
            _ if !one.is_alphanumeric() => held.extend(['%', one]),
            _ => held.push(one),
        }
        rest = &sign[one.len_utf8()..];
    }
    end(&mut runs, &mut held, &look);
    runs
}

fn end(runs: &mut Vec<Run>, held: &mut String, look: &Look) {
    if !held.is_empty() {
        runs.push(Run { text: std::mem::take(held), look: look.clone() });
    }
}

/// With `\U+0131` as the letter it stands for.
pub fn numbered(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(r"\U+") {
        out += &rest[..at];
        let digits = rest.get(at + 3..at + 7);
        match digits.and_then(|digits| char::from_u32(u32::from_str_radix(digits, 16).ok()?)) {
            Some(letter) => {
                out.push(letter);
                rest = &rest[at + 7..];
            }
            None => {
                out += r"\U+";
                rest = &rest[at + 3..];
            }
        }
    }
    out + rest
}

/// A text of several lines. Each `Vec` is a line as the text breaks it itself.
pub fn lines(text: &str, look: &Look) -> Vec<Vec<Run>> {
    let text = numbered(&text.replace("^J", r"\P").replace("^I", " ").replace("^M", ""));
    let mut lines = vec![Vec::new()];
    let mut outer: Vec<Look> = Vec::new();
    let mut look = look.clone();
    let mut held = String::new();
    let mut rest = text.as_str();
    while let Some(letter) = rest.chars().next() {
        rest = &rest[letter.len_utf8()..];
        let line = lines.last_mut().expect("there is always one");
        match letter {
            '{' => {
                end(line, &mut held, &look);
                outer.push(look.clone());
            }
            '}' => {
                end(line, &mut held, &look);
                look = outer.pop().unwrap_or(look);
            }
            '\\' => {
                let Some(word) = rest.chars().next() else { break };
                rest = &rest[word.len_utf8()..];
                match word {
                    '\\' | '{' | '}' => held.push(word),
                    '~' => held.push('\u{A0}'),
                    'P' | 'N' | 'X' => {
                        end(line, &mut held, &look);
                        lines.push(Vec::new());
                    }
                    'L' | 'l' => {
                        end(line, &mut held, &look);
                        look.is_underlined = word == 'L';
                    }
                    'O' | 'o' | 'K' | 'k' => {}
                    'S' => {
                        let (parts, after) = value(rest);
                        rest = after;
                        let parts = parts.replace(['^', '#'], "/");
                        let parts: Vec<_> = parts.split('/').map(str::trim).filter(|part| !part.is_empty()).collect();
                        if held.ends_with(|before: char| before.is_ascii_digit()) && parts.len() > 1 {
                            held.push(' ');
                        }
                        held += &parts.join("/");
                    }
                    'f' | 'F' | 'H' | 'C' | 'c' | 'W' | 'Q' | 'T' | 'A' | 'p' => {
                        let (told, after) = value(rest);
                        rest = after;
                        end(line, &mut held, &look);
                        changed(&mut look, word, told);
                    }
                    other => {
                        held.push('\\');
                        held.push(other);
                    }
                }
            }
            // `%%c` is known here too.
            '%' if rest.starts_with('%') => {
                let sign = rest[1..].chars().next().map(|sign| sign.to_ascii_lowercase());
                let meant = match sign {
                    Some('c') => 'Ø',
                    Some('d') => '°',
                    Some('p') => '±',
                    _ => {
                        held.push('%');
                        continue;
                    }
                };
                held.push(meant);
                rest = &rest[2..];
            }
            letter => held.push(letter),
        }
    }
    let line = lines.last_mut().expect("there is always one");
    end(line, &mut held, &look);
    lines
}

fn value(rest: &str) -> (&str, &str) {
    rest.split_once(';').unwrap_or((rest, ""))
}

fn changed(look: &mut Look, word: char, told: &str) {
    let number = |told: &str| told.trim().trim_end_matches(['x', 'X']).parse::<f64>().ok().filter(|number| *number > 0.0);
    match word {
        'f' | 'F' => {
            let mut parts = told.split('|');
            let name = parts.next().unwrap_or_default();
            look.family = super::family_of(name);
            for part in parts {
                match part.split_at_checked(1) {
                    Some(("b", on)) => look.is_bold = on != "0",
                    Some(("i", on)) => look.is_slanted = on != "0",
                    _ => {}
                }
            }
        }
        'H' => {
            if let Some(high) = number(told) {
                look.height = if told.trim().ends_with(['x', 'X']) { look.height * high } else { high };
            }
        }
        'W' => look.wide = number(told).unwrap_or(look.wide),
        'C' => look.color = told.trim().parse().ok().filter(|index| (1..=255).contains(index)).map(tone),
        'c' => {
            // Blue comes first.
            look.color =
                told.trim().parse::<u32>().ok().map(|told| {
                    Color::Rgb([told & 0xFF, told >> 8 & 0xFF, told >> 16 & 0xFF].map(|part| f64::from(part) / 255.0))
                });
        }
        _ => {}
    }
}

/// The lines broken where they get wider than `room`.
pub fn broken(lines: Vec<Vec<Run>>, room: f64) -> Vec<Vec<Run>> {
    // Real letters may be a little narrower than the ones that are measured.
    const SPARE: f64 = 1.02;
    if room <= 0.0 {
        return lines;
    }
    let mut all = Vec::new();
    for line in lines {
        let mut made: Vec<Run> = Vec::new();
        let mut used = 0.0;
        for run in line {
            let mut held = String::new();
            for word in run.text.split_inclusive(' ') {
                let own = width(&Run { text: word.trim_end().to_owned(), look: run.look.clone() });
                if used > 0.0 && used + own > room * SPARE {
                    end(&mut made, &mut held, &run.look);
                    if let Some(last) = made.last_mut() {
                        last.text.truncate(last.text.trim_end_matches(' ').len());
                    }
                    all.push(std::mem::take(&mut made));
                    used = 0.0;
                }
                used += width(&Run { text: word.to_owned(), look: run.look.clone() });
                held += word;
            }
            end(&mut made, &mut held, &run.look);
        }
        all.push(made);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look() -> Look {
        Look::of(&Style::default(), 10.0)
    }

    fn told(runs: &[Run]) -> String {
        runs.iter().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn signs_of_a_line() {
        let runs = line(r"%%c12 %%p0.5 45%%d %%uunder%%u \U+0131 100%% %%065", &look());
        assert_eq!(told(&runs), "Ø12 ±0.5 45° under ı 100% A");
        assert_eq!(runs.iter().filter(|run| run.look.is_underlined).map(|run| run.text.as_str()).collect::<Vec<_>>(), ["under"]);
    }

    #[test]
    fn a_text_of_several_lines_with_looks() {
        let lines = lines(r"{\fTimes New Roman|b1|i1|c0;One} \H2x;two\PH\S2^ ;O \\ \{a\}\P{\C1;red}\S1/2;", &look());
        assert_eq!(lines.iter().map(|line| told(line)).collect::<Vec<_>>(), ["One two", r"H2O \ {a}", "red1/2"]);
        let first = &lines[0][0].look;
        assert_eq!((first.family.as_str(), first.is_bold, first.is_slanted), ("Times New Roman", true, true));
        assert_eq!(lines[0].last().unwrap().look.height, 20.0);
        assert_eq!(lines[2][0].look.color, Some(Color::Rgb([1.0, 0.0, 0.0])));
        assert_eq!(lines[2][1].look.color, None);
    }

    #[test]
    fn long_lines_break_between_words() {
        let whole = lines("one two three four", &look());
        let room = width(&Run { text: "one two th".into(), look: look() });
        let broken = broken(whole, room);
        assert_eq!(broken.iter().map(|line| told(line)).collect::<Vec<_>>(), ["one two", "three four"]);
    }
}
