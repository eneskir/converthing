//! Arabic letters look different at the start, in the middle and at the end of a word. Unicode has numbers for these forms.

use super::turns::is_mark;

/// Letters by the first of their forms: alone, at the end, at the start, in the middle. Those with two forms never join the
/// letter behind them.
const FORMS: [(char, u32, u8); 74] = [
    ('ء', 0xFE80, 1),
    ('آ', 0xFE81, 2),
    ('أ', 0xFE83, 2),
    ('ؤ', 0xFE85, 2),
    ('إ', 0xFE87, 2),
    ('ئ', 0xFE89, 4),
    ('ا', 0xFE8D, 2),
    ('ب', 0xFE8F, 4),
    ('ة', 0xFE93, 2),
    ('ت', 0xFE95, 4),
    ('ث', 0xFE99, 4),
    ('ج', 0xFE9D, 4),
    ('ح', 0xFEA1, 4),
    ('خ', 0xFEA5, 4),
    ('د', 0xFEA9, 2),
    ('ذ', 0xFEAB, 2),
    ('ر', 0xFEAD, 2),
    ('ز', 0xFEAF, 2),
    ('س', 0xFEB1, 4),
    ('ش', 0xFEB5, 4),
    ('ص', 0xFEB9, 4),
    ('ض', 0xFEBD, 4),
    ('ط', 0xFEC1, 4),
    ('ظ', 0xFEC5, 4),
    ('ع', 0xFEC9, 4),
    ('غ', 0xFECD, 4),
    ('ف', 0xFED1, 4),
    ('ق', 0xFED5, 4),
    ('ك', 0xFED9, 4),
    ('ل', 0xFEDD, 4),
    ('م', 0xFEE1, 4),
    ('ن', 0xFEE5, 4),
    ('ه', 0xFEE9, 4),
    ('و', 0xFEED, 2),
    ('ى', 0xFEEF, 2),
    ('ي', 0xFEF1, 4),
    ('\u{671}', 0xFB50, 2),
    ('\u{67B}', 0xFB52, 4),
    ('\u{67E}', 0xFB56, 4),
    ('\u{680}', 0xFB5A, 4),
    ('\u{67A}', 0xFB5E, 4),
    ('\u{67F}', 0xFB62, 4),
    ('\u{679}', 0xFB66, 4),
    ('\u{6A4}', 0xFB6A, 4),
    ('\u{6A6}', 0xFB6E, 4),
    ('\u{684}', 0xFB72, 4),
    ('\u{683}', 0xFB76, 4),
    ('\u{686}', 0xFB7A, 4),
    ('\u{687}', 0xFB7E, 4),
    ('\u{68D}', 0xFB82, 2),
    ('\u{68C}', 0xFB84, 2),
    ('\u{68E}', 0xFB86, 2),
    ('\u{688}', 0xFB88, 2),
    ('\u{698}', 0xFB8A, 2),
    ('\u{691}', 0xFB8C, 2),
    ('\u{6A9}', 0xFB8E, 4),
    ('\u{6AF}', 0xFB92, 4),
    ('\u{6B3}', 0xFB96, 4),
    ('\u{6B1}', 0xFB9A, 4),
    ('\u{6BA}', 0xFB9E, 2),
    ('\u{6BB}', 0xFBA0, 4),
    ('\u{6C0}', 0xFBA4, 2),
    ('\u{6C1}', 0xFBA6, 4),
    ('\u{6BE}', 0xFBAA, 4),
    ('\u{6D2}', 0xFBAE, 2),
    ('\u{6D3}', 0xFBB0, 2),
    ('\u{6AD}', 0xFBD3, 4),
    ('\u{6C7}', 0xFBD7, 2),
    ('\u{6C6}', 0xFBD9, 2),
    ('\u{6C8}', 0xFBDB, 2),
    ('\u{6CB}', 0xFBDE, 2),
    ('\u{6C5}', 0xFBE0, 2),
    ('\u{6D0}', 0xFBE4, 4),
    ('\u{6CC}', 0xFBFC, 4),
];

/// What becomes of a letter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    Same,
    Other(char),
    /// Lam and the alef behind it are one sign.
    WithNext(char),
    /// It went into the letter before.
    Gone,
}

fn forms(letter: char) -> Option<(u32, u8)> {
    FORMS.iter().find(|(known, ..)| *known == letter).map(|(_, first, count)| (*first, *count))
}

/// Whether it joins the letter before it, and the one behind it.
fn joins(letter: char) -> (bool, bool) {
    // A line that makes words longer, and a sign that joins without being seen.
    if matches!(letter, '\u{640}' | '\u{200D}') {
        return (true, true);
    }
    forms(letter).map_or((false, false), |(_, count)| (count > 1, count == 4))
}

fn with_lam(letter: char) -> Option<u32> {
    Some(match letter {
        'آ' => 0xFEF5,
        'أ' => 0xFEF7,
        'إ' => 0xFEF9,
        'ا' => 0xFEFB,
        _ => return None,
    })
}

/// The forms of all letters, in the order they are read. Nothing where none is Arabic.
pub fn joined(letters: &[char]) -> Vec<Form> {
    if !letters.iter().any(|letter| ('\u{620}'..='\u{6D3}').contains(letter)) {
        return Vec::new();
    }
    let mut out = vec![Form::Same; letters.len()];
    let next_of = |at: usize| (at + 1..letters.len()).find(|place| !is_mark(letters[*place]));
    // Whether the letter before reaches out to this one.
    let mut is_reached = false;
    let mut at = 0;
    while at < letters.len() {
        let letter = letters[at];
        if is_mark(letter) || out[at] == Form::Gone {
            at += 1;
            continue;
        }
        let (takes, gives) = joins(letter);
        let next = next_of(at);
        let is_after = is_reached && takes;
        if let Some(form) = next.filter(|_| letter == 'ل').and_then(|next| with_lam(letters[next])) {
            out[at] = char::from_u32(form + u32::from(is_after)).map_or(Form::Same, Form::WithNext);
            if let Some(next) = next {
                out[next] = Form::Gone;
            }
            is_reached = false;
            at += 1;
            continue;
        }
        let is_before = gives && next.is_some_and(|next| joins(letters[next]).0);
        if let Some((first, count)) = forms(letter) {
            let place = match (is_after, is_before) {
                (false, false) => 0,
                (true, false) => 1,
                (false, true) => 2,
                (true, true) => 3,
            };
            out[at] = Some(place)
                .filter(|place| *place < u32::from(count))
                .and_then(|place| char::from_u32(first + place))
                .map_or(Form::Same, Form::Other);
        }
        is_reached = is_before;
        at += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> String {
        let letters: Vec<char> = text.chars().collect();
        let mut forms = joined(&letters);
        forms.resize(letters.len(), Form::Same);
        let one = |(letter, form): (&char, &Form)| match form {
            Form::Same => Some(*letter),
            Form::Other(other) | Form::WithNext(other) => Some(*other),
            Form::Gone => None,
        };
        letters.iter().zip(&forms).filter_map(one).collect()
    }

    #[test]
    fn letters_take_the_form_of_their_place() {
        assert_eq!(shown("مرحبا"), "\u{FEE3}\u{FEAE}\u{FEA3}\u{FE92}\u{FE8E}");
        assert_eq!(shown("السلام"), "\u{FE8D}\u{FEDF}\u{FEB4}\u{FEFC}\u{FEE1}");
        assert_eq!(shown("لا"), "\u{FEFB}");
        // Marks stand between letters that join.
        assert_eq!(shown("بَب"), "\u{FE91}\u{64E}\u{FE90}");
        assert_eq!(shown("پیچ"), "\u{FB58}\u{FBFF}\u{FB7B}");
        assert_eq!(shown("ء ب"), "\u{FE80} \u{FE8F}");
        assert_eq!(shown("ab"), "ab");
    }
}
