//! In which direction each letter of a line runs, by the rules of Unicode (UAX 9). Signs that force a direction are not
//! followed.

/// What a letter does to the direction, as the rules call it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Class {
    Left,
    Right,
    Arabic,
    Digit,
    ArabicDigit,
    /// Plus and minus.
    Sign,
    /// What stands at a number, such as a currency.
    AtNumber,
    /// What stands between the parts of a number.
    InNumber,
    Mark,
    Room,
    Other,
}

use Class::{Arabic, ArabicDigit, AtNumber, Digit, InNumber, Left, Mark, Other, Right, Room, Sign};

/// Whether the letter is set on or below the one before it.
pub fn is_mark(letter: char) -> bool {
    matches!(letter,
        '\u{300}'..='\u{36F}' | '\u{483}'..='\u{489}' | '\u{591}'..='\u{5BD}' | '\u{5BF}' | '\u{5C1}' | '\u{5C2}' | '\u{5C4}'
        | '\u{5C5}' | '\u{5C7}' | '\u{610}'..='\u{61A}' | '\u{64B}'..='\u{65F}' | '\u{670}' | '\u{6D6}'..='\u{6DC}'
        | '\u{6DF}'..='\u{6E4}' | '\u{6E7}' | '\u{6E8}' | '\u{6EA}'..='\u{6ED}' | '\u{8D3}'..='\u{8FF}'
        | '\u{900}'..='\u{902}' | '\u{93C}' | '\u{941}'..='\u{948}' | '\u{94D}' | '\u{E31}' | '\u{E34}'..='\u{E3A}'
        | '\u{E47}'..='\u{E4E}' | '\u{EB1}' | '\u{EB4}'..='\u{EBC}' | '\u{EC8}'..='\u{ECD}' | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{302A}'..='\u{302D}' | '\u{3099}' | '\u{309A}'
        | '\u{FE00}'..='\u{FE0F}' | '\u{FE20}'..='\u{FE2F}' | '\u{1F3FB}'..='\u{1F3FF}')
}

fn class(letter: char) -> Class {
    match letter {
        _ if is_mark(letter) => Mark,
        '0'..='9'
        | '\u{B2}'
        | '\u{B3}'
        | '\u{B9}'
        | '\u{6F0}'..='\u{6F9}'
        | '\u{2070}'..='\u{2079}'
        | '\u{2080}'..='\u{2089}' => Digit,
        '\u{600}'..='\u{605}' | '\u{660}'..='\u{669}' | '\u{66B}' | '\u{66C}' | '\u{6DD}' => ArabicDigit,
        '+' | '-' | '\u{207A}' | '\u{207B}' | '\u{2212}' => Sign,
        '#'
        | '$'
        | '%'
        | '\u{A2}'..='\u{A5}'
        | '\u{B0}'
        | '\u{B1}'
        | '\u{609}'
        | '\u{60A}'
        | '\u{66A}'
        | '\u{2030}'..='\u{2034}'
        | '\u{20A0}'..='\u{20CF}' => AtNumber,
        ',' | '.' | '/' | ':' | '\u{A0}' | '\u{60C}' | '\u{202F}' | '\u{2044}' => InNumber,
        '\u{606}' | '\u{607}' | '\u{60E}' | '\u{60F}' | '\u{6DE}' | '\u{6E9}' | '\u{FD3E}' | '\u{FD3F}' => Other,
        '\u{608}'..='\u{6FF}'
        | '\u{700}'..='\u{7BF}'
        | '\u{860}'..='\u{8FF}'
        | '\u{FB50}'..='\u{FDFF}'
        | '\u{FE70}'..='\u{FEFE}' => Arabic,
        '\u{200F}'
        | '\u{590}'..='\u{5FF}'
        | '\u{7C0}'..='\u{85F}'
        | '\u{FB1D}'..='\u{FB4F}'
        | '\u{10800}'..='\u{10FFF}'
        | '\u{1E800}'..='\u{1EFFF}' => Right,
        _ if letter.is_whitespace() => Room,
        '\u{200E}' => Left,
        _ if letter.is_alphanumeric() => Left,
        _ => Other,
    }
}

/// The sign that takes the place of this one where the writing runs to the left.
pub fn mirrored(letter: char) -> Option<char> {
    const PAIRS: [(char, char); 12] = [
        ('(', ')'),
        ('[', ']'),
        ('{', '}'),
        ('<', '>'),
        ('«', '»'),
        ('‹', '›'),
        ('≤', '≥'),
        ('⟨', '⟩'),
        ('「', '」'),
        ('『', '』'),
        ('《', '》'),
        ('【', '】'),
    ];
    PAIRS.iter().find_map(|&(open, close)| match letter {
        _ if letter == open => Some(close),
        _ if letter == close => Some(open),
        _ => None,
    })
}

/// The levels of the letters: even ones run to the right, odd ones to the left. Nothing where all run to the right.
pub fn levels(letters: &[char], is_turned: bool) -> Vec<u8> {
    let has_turned = |letter: &char| *letter >= '\u{590}' && matches!(class(*letter), Right | Arabic | ArabicDigit);
    if !is_turned && !letters.iter().any(has_turned) {
        return Vec::new();
    }
    let base = u8::from(is_turned);
    let of_page = if is_turned { Right } else { Left };
    let mut classes: Vec<Class> = letters.iter().map(|letter| class(*letter)).collect();
    settle_numbers(&mut classes, of_page);
    settle_pairs(letters, &mut classes, of_page);
    settle_rest(&mut classes, of_page);
    let level = |class: &Class| match (class, base) {
        (Left, 0) => 0,
        (Right, _) => 1,
        _ => 2,
    };
    classes.iter().map(level).collect()
}

/// Rules W1 to W7.
fn settle_numbers(classes: &mut [Class], of_page: Class) {
    let (mut before, mut strong) = (of_page, of_page);
    for class in classes.iter_mut() {
        if *class == Mark {
            *class = before;
        }
        before = *class;
        match *class {
            Left | Right | Arabic => strong = *class,
            Digit if strong == Arabic => *class = ArabicDigit,
            _ => {}
        }
    }
    classes.iter_mut().filter(|class| **class == Arabic).for_each(|class| *class = Right);
    for at in 1..classes.len().saturating_sub(1) {
        let (left, right) = (classes[at - 1], classes[at + 1]);
        let joins = match classes[at] {
            Sign => left == Digit,
            InNumber => matches!(left, Digit | ArabicDigit),
            _ => false,
        };
        if joins && left == right {
            classes[at] = left;
        }
    }
    let mut at = 0;
    while at < classes.len() {
        let end = at + classes[at..].iter().take_while(|class| **class == AtNumber).count();
        if end > at {
            let is_at_number = at > 0 && classes[at - 1] == Digit || classes.get(end) == Some(&Digit);
            classes[at..end].fill(if is_at_number { Digit } else { Other });
        }
        at = end.max(at + 1);
    }
    let mut strong = of_page;
    for class in classes.iter_mut() {
        match *class {
            Left | Right => strong = *class,
            Sign | InNumber => *class = Other,
            Digit if strong == Left => *class = Left,
            _ => {}
        }
    }
}

/// What a letter counts for among those that have no direction of their own.
fn strong(class: Class) -> Option<Class> {
    match class {
        Left => Some(Left),
        Right | Digit | ArabicDigit => Some(Right),
        _ => None,
    }
}

/// Brackets go with what is in them: rule N0.
fn settle_pairs(letters: &[char], classes: &mut [Class], of_page: Class) {
    const DEEPEST: usize = 63;
    let mut open: Vec<(char, usize)> = Vec::new();
    let mut pairs = Vec::new();
    for (at, &letter) in letters.iter().enumerate() {
        if classes[at] != Other {
            continue;
        }
        match letter {
            '(' | '[' | '{' if open.len() < DEEPEST => open.push((letter, at)),
            ')' | ']' | '}' => {
                if let Some(place) = open.iter().rposition(|(sign, _)| mirrored(*sign) == Some(letter)) {
                    pairs.push((open[place].1, at));
                    open.truncate(place);
                }
            }
            _ => {}
        }
    }
    pairs.sort_unstable();
    // The direction before each letter, as long as nothing before it changes.
    let mut last = of_page;
    let mut at = 0;
    for (from, to) in pairs {
        while at < from {
            last = strong(classes[at]).unwrap_or(last);
            at += 1;
        }
        let mut inside = classes[from + 1..to].iter().filter_map(|class| strong(*class));
        let has_same = inside.clone().any(|class| class == of_page);
        let new = if has_same {
            Some(of_page)
        } else if inside.next().is_some() {
            Some(last)
        } else {
            None
        };
        if let Some(new) = new {
            (classes[from], classes[to]) = (new, new);
        }
    }
}

/// Rules N1 and N2.
fn settle_rest(classes: &mut [Class], of_page: Class) {
    let mut at = 0;
    let mut before = of_page;
    while at < classes.len() {
        if let Some(class) = strong(classes[at]) {
            before = class;
            at += 1;
            continue;
        }
        let end = at + classes[at..].iter().take_while(|class| strong(**class).is_none()).count();
        let after = classes.get(end).and_then(|class| strong(*class)).unwrap_or(of_page);
        classes[at..end].fill(if before == after { before } else { of_page });
        at = end;
    }
}

/// The order in which pieces of a line with these levels stand from left to right.
pub fn order(levels: &[u8]) -> Vec<usize> {
    let mut places: Vec<usize> = (0..levels.len()).collect();
    let highest = levels.iter().copied().max().unwrap_or(0);
    for level in (1..=highest).rev() {
        let mut at = 0;
        while at < levels.len() {
            let end = at + levels[at..].iter().take_while(|known| **known >= level).count();
            places[at..end].reverse();
            at = end.max(at + 1);
        }
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As it stands on paper, from left to right.
    fn seen(text: &str, is_turned: bool) -> String {
        let letters: Vec<char> = text.chars().collect();
        let mut levels = levels(&letters, is_turned);
        levels.resize(letters.len(), 0);
        order(&levels).into_iter().map(|at| letters[at]).collect()
    }

    #[test]
    fn lines_with_two_directions_are_laid_out() {
        assert_eq!(seen("only this", false), "only this");
        assert!(levels(&['a', '1'], false).is_empty());
        assert_eq!(seen("car means אבג here", false), "car means גבא here");
        assert_eq!(seen("אבג 123 דה", true), "הד 123 גבא");
        assert_eq!(seen("אבג abc-1 דה.", true), ".הד abc-1 גבא");
        assert_eq!(seen("مبا 12,5% م", true), "م %12,5 ابم");
        // A currency belongs to its number only if nothing stands between them.
        assert_eq!(seen("price אבג 5€ now", false), "price 5€ גבא now");
        assert_eq!(seen("price אבג 5 € now", false), "price 5 גבא € now");
        assert_eq!(seen("אב (cd) ה", true), "ה )cd( בא");
        assert_eq!(seen("a (אב) c", false), "a (בא) c");
    }

    #[test]
    fn a_line_of_any_signs_keeps_all_of_them() {
        let signs = ['a', 'א', 'م', '1', '٣', '+', '%', '.', '\u{301}', ' ', '(', ')', '!'];
        let mut state = 7_usize;
        for _ in 0..2000 {
            let letters: Vec<char> = (0..12)
                .map(|_| {
                    state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
                    signs[(state >> 8) % signs.len()]
                })
                .collect();
            for is_turned in [false, true] {
                let levels = levels(&letters, is_turned);
                assert!(levels.is_empty() || levels.len() == letters.len());
                let mut places = order(&levels);
                places.sort_unstable();
                assert_eq!(places, (0..levels.len()).collect::<Vec<_>>());
            }
        }
    }
}
