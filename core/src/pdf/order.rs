//! Letters of Hebrew, Arabic and the like, which are read from right to left: a page has them as they are seen.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    ToRight,
    ToLeft,
}

/// Which way a letter is read. Digits, signs and spaces go with the letters around them.
pub fn way_of(letter: char) -> Option<Way> {
    match u32::from(letter) {
        0x590..=0x5ff | 0x700..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x1_0800..=0x1_0fff | 0x1_e800..=0x1_efff => {
            Some(Way::ToLeft)
        }
        // Arabic, whose digits and signs are among the letters.
        0x600..=0x6ff => (!is_digit(letter) && !matches!(letter, '،' | '؛' | '؟' | '٪' | '٫' | '٬' | '٭')).then_some(Way::ToLeft),
        _ => letter.is_alphabetic().then_some(Way::ToRight),
    }
}

fn is_digit(letter: char) -> bool {
    letter.is_ascii_digit() || matches!(letter, '٠'..='٩' | '۰'..='۹')
}

/// Whether most letters are read from right to left, or the first and the last are, as around a long name in other letters.
pub fn runs_left(text: &str) -> bool {
    let ways = || text.chars().filter_map(way_of);
    let is_left = |way: Option<Way>| way == Some(Way::ToLeft);
    let to_left = ways().filter(|way| *way == Way::ToLeft).count();
    to_left > 0 && (to_left * 2 >= ways().count() || is_left(ways().next()) && is_left(ways().next_back()))
}

/// The letters of one line in the order in which they are read, from the order in which they are seen, or back.
pub fn turned(line: &str) -> String {
    if !line.chars().any(|letter| way_of(letter) == Some(Way::ToLeft)) {
        return line.to_owned();
    }
    let mut letters: Vec<_> = line.chars().collect();
    if runs_left(line) {
        turn(&mut letters);
        return letters.into_iter().collect();
    }
    let ways: Vec<_> = letters.iter().map(|letter| way_of(*letter)).collect();
    let mut at = 0;
    while at < letters.len() {
        if ways[at] != Some(Way::ToLeft) {
            at += 1;
            continue;
        }
        let end = ways[at..].iter().position(|way| *way == Some(Way::ToRight)).map_or(letters.len(), |count| at + count);
        let last = ways[at..end].iter().rposition(|way| *way == Some(Way::ToLeft)).map_or(at, |count| at + count);
        turn(&mut letters[at..=last]);
        at = end;
    }
    letters.into_iter().collect()
}

/// Turns letters around, but for numbers and words that are read from left to right.
fn turn(letters: &mut [char]) {
    letters.reverse();
    let mut at = 0;
    while at < letters.len() {
        let kept = kept_from(letters, at);
        letters[kept.clone()].reverse();
        if let Some(letter) = letters.get_mut(at).filter(|_| kept.is_empty()) {
            *letter = mirrored(*letter);
        }
        at = kept.end.max(at + 1);
    }
}

/// The words and numbers from here on that keep their order, with what stands between them.
fn kept_from(letters: &[char], start: usize) -> Range<usize> {
    let is_word = |letter: char| way_of(letter) == Some(Way::ToRight);
    let is_kept = |letter: char| is_word(letter) || is_digit(letter);
    if !letters.get(start).is_some_and(|letter| is_kept(*letter)) {
        return start..start;
    }
    let (mut end, mut has_word) = (start, false);
    for (at, letter) in letters.iter().enumerate().skip(start) {
        if is_kept(*letter) {
            has_word |= is_word(*letter);
            end = at + 1;
        } else {
            // One space parts the name and the number of a thing.
            let is_joint = *letter == ' ' && letters.get(at + 1).is_some_and(|next| is_word(*next));
            if way_of(*letter) == Some(Way::ToLeft) || !(has_word || is_joint || is_inside_number(letters, at)) {
                break;
            }
        }
    }
    start..end
}

/// A point or a slash between two digits, as in 1,240.00 or 12/26.
fn is_inside_number(letters: &[char], at: usize) -> bool {
    let is_beside = |at: Option<usize>| at.and_then(|at| letters.get(at)).is_some_and(|letter| is_digit(*letter));
    matches!(letters[at], '.' | ',' | ':' | '/' | '-' | '٫' | '٬') && is_beside(at.checked_sub(1)) && is_beside(Some(at + 1))
}

fn mirrored(letter: char) -> char {
    const PAIRS: [(char, char); 6] = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>'), ('«', '»'), ('‹', '›')];
    PAIRS
        .iter()
        .find_map(|(one, other)| match letter {
            _ if letter == *one => Some(*other),
            _ if letter == *other => Some(*one),
            _ => None,
        })
        .unwrap_or(letter)
}

/// What one glyph says, as it is seen from left to right and with the letters that people type: fonts have a form of each
/// Arabic letter for its place in the word.
pub fn seen(glyph: &str) -> String {
    let is_shaped = |letter: char| matches!(letter, '\u{fb1d}'..='\u{fbff}' | '\u{fe80}'..='\u{fefc}');
    let typed = if glyph.chars().any(is_shaped) {
        glyph.chars().map(|letter| typed(letter).unwrap_or_else(|| letter.to_string())).collect()
    } else {
        glyph.to_owned()
    };
    if typed.chars().any(|letter| way_of(letter) == Some(Way::ToLeft)) { typed.chars().rev().collect() } else { typed }
}

/// For a form of a letter the letter, or several that share one form.
fn typed(form: char) -> Option<String> {
    let mut left = u32::from(form);
    let (first, letters) = FORMS.iter().rev().find(|(first, _)| *first <= left)?;
    left -= first;
    for entry in letters.split(' ') {
        let count = entry.chars().last()?.to_digit(10)?;
        if left < count {
            let letters = &entry[..entry.len() - 1];
            return (!letters.is_empty()).then(|| letters.to_owned());
        }
        left -= count;
    }
    None
}

/// From a first code on: letters, and how many forms they have there.
const FORMS: [(u32, &str); 5] = [
    (
        0xfb1d,
        "יִ1 1 ײַ1 ע1 א1 ד1 ה1 כ1 ל1 ם1 ר1 ת1 +1 שׁ1 שׂ1 שּׁ1 שּׂ1 אַ1 אָ1 אּ1 בּ1 גּ1 דּ1 הּ1 וּ1 זּ1 1 טּ1 יּ1 ךּ1 כּ1 לּ1 1 מּ1 1 \
         נּ1 סּ1 1 ףּ1 פּ1 1 צּ1 קּ1 רּ1 שּ1 תּ1 וֹ1 בֿ1 כֿ1 פֿ1 אל1",
    ),
    (0xfb50, "ٱ2 ٻ4 پ4 ڀ4 ٺ4 ٿ4 ٹ4 ڤ4 ڦ4 ڄ4 ڃ4 چ4 ڇ4 ڍ2 ڌ2 ڎ2 ڈ2 ژ2 ڑ2 ک4 گ4 ڳ4 ڱ4 ں2 ڻ4 ۀ2 ہ4 ھ4 ے2 ۓ2"),
    (0xfbd3, "ڭ4 ۇ2 ۆ2 ۈ2 ۇٴ1 ۋ2 ۅ2 ۉ2 ې4 ى2"),
    (0xfbfc, "ی4"),
    (
        0xfe80,
        "ء1 آ2 أ2 ؤ2 إ2 ئ4 ا2 ب4 ة2 ت4 ث4 ج4 ح4 خ4 د2 ذ2 ر2 ز2 س4 ش4 ص4 ض4 ط4 ظ4 ع4 غ4 ف4 ق4 ك4 ل4 م4 ن4 ه4 و2 ى2 ي4 \
         لآ2 لأ2 لإ2 لا2",
    ),
];

/// The same line for a program that reads every line from left to right: marks without a width keep signs and numbers at
/// its ends with their letters.
pub fn held(line: &str) -> String {
    const MARK: char = '\u{200f}';
    if !runs_left(line) {
        return line.to_owned();
    }
    let is_open = |letter: Option<char>| letter.is_some_and(|letter| way_of(letter).is_none());
    let mark = |is_open: bool| if is_open { MARK.to_string() } else { String::new() };
    [mark(is_open(line.chars().next())), line.to_owned(), mark(is_open(line.chars().last()))].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_turned_and_turned_back() {
        for (seen, read) in [
            ("plain words, 12.5", "plain words, 12.5"),
            ("םלוע םולש", "שלום עולם"),
            (".1,240.00 ריחמ", "מחיר 1,240.00."),
            ("מ\"עב Studio Nord תרבח", "חברת Studio Nord בע\"מ"),
            ("say םולש to all", "say שלום to all"),
            ("(ןושאר) קרפ", "פרק (ראשון)"),
            ("26 ,12 גבא", "אבג 12, 26"),
            ("ملاس", "سالم"),
        ] {
            assert_eq!(turned(seen), read, "{seen}");
            assert_eq!(turned(read), seen, "{read}");
        }
    }

    #[test]
    fn forms_become_letters() {
        for (form, letters) in [
            ('\u{fefb}', "لا"),
            ('\u{fee3}', "م"),
            ('\u{fefc}', "لا"),
            ('\u{fb2a}', "שׁ"),
            ('\u{fb4f}', "אל"),
            ('\u{fb58}', "پ"),
            ('\u{fbff}', "ی"),
            ('\u{fbd6}', "ڭ"),
        ] {
            assert_eq!(typed(form).as_deref(), Some(letters), "{:x}", u32::from(form));
            assert_eq!(turned(&seen(&form.to_string())), letters);
        }
        for form in ['\u{fb1e}', '\u{fb37}', '\u{fbb2}', '\u{fbc2}'] {
            assert_eq!(typed(form), None, "{:x}", u32::from(form));
        }
        assert_eq!(seen("fi"), "fi");
    }

    #[test]
    fn signs_at_the_ends_are_held() {
        assert_eq!(held("שלום."), "שלום.\u{200f}");
        assert_eq!(held("12 שלום"), "\u{200f}12 שלום");
        assert_eq!(held("שלום"), "שלום");
        assert_eq!(held("12."), "12.");
    }
}
