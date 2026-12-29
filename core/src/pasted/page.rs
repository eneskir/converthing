//! The copied part of a web page. It lies in the page it was taken from, and a head in front says where.

/// The page with nothing of its text but what was copied. The elements around that stay, since rows without their table
/// would be no table.
pub fn part_of(held: &[u8]) -> Vec<u8> {
    let place = |name: &str| {
        let head = &held[..held.len().min(LONGEST_HEAD)];
        let at = head.windows(name.len()).position(|word| word.eq_ignore_ascii_case(name.as_bytes()))? + name.len();
        let mut digits = head[at..].iter().take_while(|byte| byte.is_ascii_digit());
        digits.try_fold(0_usize, |all, digit| all.checked_mul(10)?.checked_add(usize::from(digit - b'0')))
    };
    let whole = held.split(|&byte| byte == 0).next().unwrap_or_default();
    // Some programs count wrong, but the marks around the part are nearly always there.
    let part = marked(whole).or_else(|| {
        let (from, to) = (place("StartFragment:")?, place("EndFragment:")?);
        (from > 0 && from < to && to <= whole.len()).then_some((from, to))
    });
    let begin = whole.iter().position(|&byte| byte == b'<').unwrap_or(0);
    let (from, to) = part.unwrap_or((begin, whole.len()));
    [LETTERS, &elements(whole.get(begin..from).unwrap_or_default()), &whole[from..to]].concat()
}

const LONGEST_HEAD: usize = 1000;
/// Says that the letters are written as UTF-8, whatever the page says of itself.
const LETTERS: &[u8] = "\u{FEFF}".as_bytes();

fn marked(whole: &[u8]) -> Option<(usize, usize)> {
    const BEGIN: &[u8] = b"<!--StartFragment";
    const END: &[u8] = b"<!--EndFragment";
    let from = find(whole, BEGIN)?;
    let from = from + find(&whole[from..], b"-->")? + 3;
    let to = whole.windows(END.len()).rposition(|word| word.eq_ignore_ascii_case(END))?;
    (from <= to).then_some((from, to))
}

fn find(text: &[u8], word: &[u8]) -> Option<usize> {
    text.windows(word.len()).position(|part| part.eq_ignore_ascii_case(word))
}

/// The elements that are open where the copied part begins, and how they look, without any words between them.
fn elements(before: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = before;
    while let Some(at) = rest.iter().position(|&byte| byte == b'<') {
        rest = &rest[at..];
        let is_one = |name: &[u8]| rest.get(1..=name.len()).is_some_and(|word| word.eq_ignore_ascii_case(name));
        let (end, is_kept): (&[u8], _) = match () {
            () if rest.starts_with(b"<!--") => (b"-->", false),
            () if is_one(b"style") => (b"</style>", true),
            () if is_one(b"title") => (b"</title>", false),
            () if is_one(b"script") => (b"</script>", false),
            () => (b">", true),
        };
        let Some(length) = find(rest, end).map(|at| at + end.len()) else { break };
        if is_kept {
            out.extend_from_slice(&rest[..length]);
        }
        rest = &rest[length..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(held: &str) -> String {
        String::from_utf8(part_of(held.as_bytes())).unwrap().trim_start_matches('\u{FEFF}').to_owned()
    }

    /// As programs write it, with the places of the part.
    fn held(before: &str, part: &str, behind: &str) -> String {
        let head = |places: [usize; 4]| {
            let [a, b, c, d] = places;
            format!("Version:0.9\r\nStartHTML:{a:010}\r\nEndHTML:{b:010}\r\nStartFragment:{c:010}\r\nEndFragment:{d:010}\r\n")
        };
        let begin = head([0; 4]).len();
        let from = begin + before.len();
        let to = from + part.len();
        format!("{}{before}{part}{behind}\0garbage", head([begin, to + behind.len(), from, to]))
    }

    #[test]
    fn only_the_copied_part_keeps_its_words() {
        let page = held("<html><body><p>before <b>", "ığüşöç 照片", "</b> behind</p></body></html>");
        assert_eq!(part(&page), "<html><body><p><b>ığüşöç 照片");
        let with_marks = held(
            "<html><head><title>of</title><style>td {x: y}</style></head><table>\r\n<!--StartFragment-->",
            "<tr><td>1</td></tr>",
            "<!--EndFragment--></table>",
        );
        assert_eq!(part(&with_marks), "<html><head><style>td {x: y}</style></head><table><tr><td>1</td></tr>");
    }

    #[test]
    fn wrong_places_do_no_harm() {
        assert_eq!(part("StartFragment:0000000900\r\nEndFragment:0000000950\r\n<b>all</b>"), "<b>all</b>");
        assert_eq!(
            part("StartFragment:-1\r\nEndFragment:-1\r\n<i>x</i><!--StartFragment--><b>all</b><!--EndFragment-->"),
            "<i></i><b>all</b>"
        );
        assert_eq!(
            part("StartFragment:99999999999999999999999\r\nEndFragment:5\r\nno page"),
            "StartFragment:99999999999999999999999\r\nEndFragment:5\r\nno page"
        );
        assert_eq!(part(""), "");
        let whole = held("<p>a", "b", "c</p>").into_bytes();
        (0..whole.len()).for_each(|end| drop(part_of(&whole[..end])));
    }
}
