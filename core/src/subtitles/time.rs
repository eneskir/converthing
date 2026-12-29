//! Times and lines, however a program or a hand wrote them.

/// Thousandths of a second from the beginning of the video.
pub type Time = i64;

/// The lines of a text without their ends. Some programs end a line twice, and every second one is empty then.
pub fn lines(text: &str) -> Vec<&str> {
    const FEW: usize = 8;
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
        let (line, after) = rest.split_at(end);
        lines.push(line.trim_matches(['\0', '\u{FEFF}']));
        rest = ["\r\r\n", "\r\n", "\n", "\r"].iter().find_map(|mark| after.strip_prefix(mark)).unwrap_or("");
    }
    let is_blank = |line: &&&str| line.trim().is_empty();
    let is_double = lines.len() > FEW
        && lines.iter().skip(1).step_by(2).all(|line| is_blank(&line))
        && lines.iter().step_by(2).filter(is_blank).count() * 2 < lines.len() / 2;
    if is_double { lines.into_iter().step_by(2).collect() } else { lines }
}

/// Reads one number after the other, with spaces between them if somebody left some.
struct Digits<'a>(&'a str);

impl Digits<'_> {
    fn number(&mut self) -> Option<&str> {
        let text = self.0.trim_start();
        let end = text.find(|sign: char| !sign.is_ascii_digit()).unwrap_or(text.len());
        let (number, rest) = text.split_at(end);
        self.0 = rest;
        Some(number).filter(|number| !number.is_empty())
    }

    /// A sign that parts numbers, if another number follows it.
    fn sign(&mut self) -> Option<char> {
        let text = self.0.trim_start();
        let sign = text.chars().next().filter(|sign| ":;.,：".contains(*sign))?;
        let rest = &text[sign.len_utf8()..];
        rest.trim_start().starts_with(|sign: char| sign.is_ascii_digit()).then(|| {
            self.0 = rest;
            sign
        })
    }
}

/// Hours, minutes, seconds and parts of a second at the beginning of the text, and what follows them. Hours and parts may be
/// missing.
pub fn read(text: &str) -> Option<(Time, &str)> {
    /// A video of a thousand hours is none.
    const MOST: usize = 9;
    let text = text.trim_start();
    let (text, sign) = text.strip_prefix('-').map_or((text, 1), |rest| (rest, -1));
    let mut digits = Digits(text);
    let mut numbers = vec![digits.number()?.to_owned()];
    let mut parts = None;
    while numbers.len() < 4 && parts.is_none() {
        let Some(sign) = digits.sign() else { break };
        let number = digits.number()?.to_owned();
        if numbers.len() == 1 && ",.".contains(sign) {
            return None;
        }
        // A fourth number is always parts of a second, whatever stands before it.
        if numbers.len() == 3 || numbers.len() == 2 && ",.".contains(sign) {
            parts = Some(number);
        } else {
            numbers.push(number);
        }
    }
    if numbers.len() < 2 || numbers.iter().any(|number| number.len() > MOST) {
        return None;
    }
    let seconds = numbers.iter().try_fold(0_i64, |all, number| Some(all * 60 + number.parse::<i64>().ok()?))?;
    let parts = parts.map_or(0, |parts| {
        let three: String = parts.chars().chain("000".chars()).take(3).collect();
        three.parse::<i64>().unwrap_or(0)
    });
    Some((sign * (seconds * 1000 + parts), digits.0))
}

/// `01:02:03,456`, with so many digits for the hours and the parts of a second.
pub fn written(time: Time, hours: usize, parts: usize, sign: char) -> String {
    let step = 10_i64.pow(3 - parts as u32);
    let time = (time + step / 2) / step;
    let whole = 10_i64.pow(parts as u32);
    let (seconds, rest) = (time / whole, time % whole);
    format!("{:0hours$}:{:02}:{:02}{sign}{rest:0parts$}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_however_they_are_written() {
        for (text, time, rest) in [
            ("00:00:01,500 --> x", 1500, " --> x"),
            ("1:02:03.4", 3_723_400, ""),
            ("02:03.456 line:0", 123_456, " line:0"),
            ("00: 00: 01 , 25", 1250, ""),
            ("00:00:01:750", 1750, ""),
            ("00;00;07", 7000, ""),
            ("-00:00:01,000", -1000, ""),
            ("100:00:00.0009", 360_000_000, ""),
        ] {
            assert_eq!(read(text), Some((time, rest)), "{text}");
        }
        for wrong in ["", "12", "a:b", ":01:02", "9999999999:00:00", "1,5"] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn times_are_rounded_to_what_is_written() {
        assert_eq!(written(3_723_456, 2, 3, ','), "01:02:03,456");
        assert_eq!(written(3_723_456, 1, 2, '.'), "1:02:03.46");
        assert_eq!(written(59_999, 1, 2, '.'), "0:01:00.00");
        assert_eq!(written(360_000_000, 2, 3, '.'), "100:00:00.000");
    }

    #[test]
    fn lines_end_in_every_way() {
        assert_eq!(lines("a\r\nb\nc\rd\r\r\n\r\ne"), ["a", "b", "c", "d", "", "e"]);
        assert_eq!(lines("1\n\na\n\nb\n\n\n\n2\n\na\n\n"), ["1", "a", "b", "", "2", "a"]);
        assert_eq!(lines("1\na\nb\n\n2\na\nb\n\n3\na\nb\n").len(), 11);
    }
}
