//! Where a line may end: the rules of Unicode (UAX 14) as far as they matter here, and those of good typesetting.

use super::super::is_wide;
use super::turns::is_mark;

/// Short words that stay with the number before them.
const UNITS: [&str; 72] = [
    "%", "‰", "°", "°C", "°F", "€", "$", "£", "¥", "₺", "₽", "₴", "₹", "₩", "TL", "Kč", "zł", "kr", "kr.", "Ft", "lei", "Fr.",
    "nm", "µm", "mm", "cm", "dm", "m", "km", "m²", "m³", "km²", "cm²", "ha", "mg", "g", "kg", "t", "ml", "cl", "dl", "l", "L",
    "ms", "s", "min", "min.", "h", "km/h", "m/s", "Hz", "kHz", "MHz", "GHz", "V", "A", "W", "kW", "kWh", "N", "Pa", "J", "K",
    "B", "kB", "KB", "MB", "GB", "TB", "px", "pt", "dpi",
];

/// Short words that stay with the number behind them.
const BEFORE_NUMBERS: [&str; 24] = [
    "§", "§§", "№", "No.", "no.", "Nr.", "nr.", "S.", "s.", "p.", "pp.", "Fig.", "fig.", "Abb.", "Tab.", "Bd.", "vol.", "Vol.",
    "ch.", "art.", "Art.", "Şek.", "Sf.", "sf.",
];

/// Signs that open what comes behind them.
fn opens(letter: char) -> bool {
    matches!(letter, '(' | '[' | '{' | '¿' | '¡' | '‚' | '„' | '⟨' | '「' | '『' | '《' | '〈' | '【' | '〔' | '（' | '［' | '｛')
}

/// Whether the sign at this place opens something. Some quotation marks open in one language and close in another.
fn opens_at(letters: &[char], at: usize) -> bool {
    let is_first = |at: usize| at == 0 || is_room(letters[at - 1]) || opens(letters[at - 1]) || letters[at - 1] == '\u{A0}';
    opens(letters[at]) || matches!(letters[at], '“' | '‘' | '«' | '»') && is_first(at)
}

/// Signs that no line begins with.
fn never_first(letter: char) -> bool {
    matches!(
        letter,
        '!' | ')'
            | ','
            | '.'
            | ':'
            | ';'
            | '?'
            | ']'
            | '}'
            | '’'
            | '”'
            | '…'
            | '⟩'
            | '、'
            | '。'
            | '，'
            | '．'
            | '：'
            | '；'
            | '？'
            | '！'
            | '」'
            | '』'
            | '》'
            | '〉'
            | '】'
            | '〕'
            | '）'
            | '］'
            | '｝'
            | '・'
            | '‥'
            | 'ー'
            | '々'
            | '〻'
            | '゛'
            | '゜'
            | 'ヽ'
            | 'ヾ'
            | 'ゝ'
            | 'ゞ'
            | '％'
            | '‰'
            | 'ぁ'
            | 'ぃ'
            | 'ぅ'
            | 'ぇ'
            | 'ぉ'
            | 'っ'
            | 'ゃ'
            | 'ゅ'
            | 'ょ'
            | 'ゎ'
            | 'ゕ'
            | 'ゖ'
            | 'ァ'
            | 'ィ'
            | 'ゥ'
            | 'ェ'
            | 'ォ'
            | 'ッ'
            | 'ャ'
            | 'ュ'
            | 'ョ'
            | 'ヮ'
            | 'ヵ'
            | 'ヶ'
            | '〜'
    )
}

/// Korean has room between its words, unlike its neighbours.
fn is_korean(letter: char) -> bool {
    matches!(letter, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{AC00}'..='\u{D7FF}')
}

fn is_eastern(letter: char) -> bool {
    (is_wide(letter) || ('\u{3000}'..='\u{303F}').contains(&letter)) && !is_korean(letter)
}

/// Room at which a line may end.
pub fn is_room(letter: char) -> bool {
    matches!(letter, ' ' | '\t' | '\u{1680}' | '\u{2000}'..='\u{2006}' | '\u{2008}'..='\u{200A}' | '\u{205F}' | '\u{3000}')
}

/// Whether a line may end before each letter.
pub fn breaks(letters: &[char]) -> Vec<bool> {
    let mut out = vec![false; letters.len()];
    for at in 1..letters.len() {
        out[at] = if is_room(letters[at - 1]) { after_room(letters, at) } else { inside(letters, at) };
    }
    out
}

fn word_before(letters: &[char], end: usize) -> &[char] {
    const LONGEST: usize = 24;
    let start = letters[..end].iter().rev().take(LONGEST).take_while(|letter| !is_room(**letter)).count();
    &letters[end - start..end]
}

fn word_from(letters: &[char], start: usize) -> &[char] {
    const LONGEST: usize = 24;
    let length = letters[start..].iter().take(LONGEST).take_while(|letter| !is_room(**letter)).count();
    &letters[start..start + length]
}

fn is_word(word: &[char], known: &[&str]) -> bool {
    known.iter().any(|known| known.chars().eq(word.iter().copied()))
}

fn after_room(letters: &[char], at: usize) -> bool {
    let next = letters[at];
    if is_room(next) {
        return false;
    }
    let is_single = at >= 2 && !is_room(letters[at - 2]);
    let before = letters.get(at.wrapping_sub(2)).copied().unwrap_or(' ');
    if !is_single {
        return true;
    }
    let is_end = |place: usize| letters.get(place).is_none_or(|letter| is_room(*letter) || never_first(*letter));
    // French sets room before these, and around its quotation marks.
    let is_french = matches!(next, '!' | '?' | ':' | ';' | '»') && is_end(at + 1);
    // A dash between words stays at the end of the line.
    let is_dash = matches!(next, '–' | '—') && is_end(at + 1);
    if is_french || is_dash || opens_at(letters, at - 2) {
        return false;
    }
    let ends_in_digit = before.is_ascii_digit();
    if ends_in_digit {
        let word = word_from(letters, at);
        let bare = word.iter().rposition(|letter| !never_first(*letter)).map_or(word, |last| &word[..=last]);
        if is_word(word, &UNITS) || is_word(bare, &UNITS) {
            return false;
        }
        // The groups of a large number.
        let is_group =
            word.len() >= 3 && word[..3].iter().all(char::is_ascii_digit) && !word.get(3).is_some_and(char::is_ascii_digit);
        let head = word_before(letters, at - 1);
        if is_group && head.len() <= 3 && head.iter().all(char::is_ascii_digit) {
            return false;
        }
    }
    !(next.is_ascii_digit() && is_word(word_before(letters, at - 1), &BEFORE_NUMBERS))
}

fn inside(letters: &[char], at: usize) -> bool {
    let (before, next) = (letters[at - 1], letters[at]);
    if is_room(next) || is_mark(next) || never_first(next) || opens_at(letters, at - 1) {
        return false;
    }
    let is_letter = |letter: char| letter.is_alphanumeric();
    match (before, next) {
        ('\u{200B}' | '\u{AD}', _) => true,
        ('\u{A0}' | '\u{202F}' | '\u{2007}' | '\u{2060}' | '\u{2011}' | '\u{FEFF}' | '\u{200D}', _)
        | (_, '\u{A0}' | '\u{202F}' | '\u{2007}' | '\u{2060}' | '\u{2011}' | '\u{FEFF}' | '\u{200D}' | '\u{200B}' | '\u{AD}') => {
            false
        }
        ('-' | '\u{2010}', _) => at >= 2 && letters[at - 2].is_alphabetic() && next.is_alphabetic(),
        ('–', _) => is_letter(next) && !next.is_ascii_digit() && at >= 2 && is_letter(letters[at - 2]),
        ('—', _) => is_letter(next) || opens(next),
        // Addresses are long; `km/h` and `and/or` are not.
        ('/', _) => is_letter(next) && word_before(letters, at).len() > 7 && letters[at - 2] != '/',
        ('?' | '&' | '=', _) => is_letter(next) && word_before(letters, at).len() > 15,
        _ => is_eastern(before) || is_eastern(next) && !matches!(before, '\u{FFFC}'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> String {
        let letters: Vec<char> = text.chars().collect();
        let breaks = breaks(&letters);
        letters.iter().zip(breaks).flat_map(|(letter, may)| may.then_some('|').into_iter().chain([*letter])).collect()
    }

    #[test]
    fn lines_end_where_readers_expect_it() {
        for (text, wanted) in [
            ("one two,  three.", "one |two,  |three."),
            ("5 km and 10 % of 1 234 567 €, 20 °C.", "5 km |and |10 % |of |1 234 567 €, |20 °C."),
            ("§ 5, No. 7 and Nr. x", "§ 5, |No. 7 |and |Nr. |x"),
            ("well-known, -5, 1-2, 1914–1918", "well-|known, |-5, |1-2, |1914–1918"),
            ("this – or that — here", "this – |or |that — |here"),
            ("Quoi ? « Oui » !", "Quoi ? |« Oui » !"),
            ("er sagte »Wort« und „mehr“ dort", "er |sagte |»Wort« |und |„mehr“ |dort"),
            ("km/h and/or", "km/h |and/or"),
            ("https://example.com/a/b", "https://example.com/|a/|b"),
            ("a\u{A0}b c\u{AD}d", "a\u{A0}b |c\u{AD}|d"),
            ("中文，「日本」。ちょっと", "中|文，|「日|本」。|ちょっ|と"),
            ("한국어 문장", "한국어 |문장"),
            ("說 Windows 好", "說 |Windows |好"),
        ] {
            assert_eq!(shown(text), wanted);
        }
    }
}
