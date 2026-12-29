//! Splits a drawing into its words. The language is PostScript's, in the few forms that Illustrator writes.

use crate::pdf::filter::{ascii_85, ascii_hex};

#[derive(Clone, Debug, PartialEq)]
pub enum Token<'a> {
    Number(f64),
    /// Without its slash.
    Name(&'a [u8]),
    Text(Vec<u8>),
    Open,
    Close,
    Word(&'a [u8]),
    /// The rest of a line from its percent sign on.
    Comment(&'a [u8]),
}

/// Where the word stands from there on.
pub fn find(data: &[u8], from: usize, word: &[u8]) -> Option<usize> {
    data.get(from..)?.windows(word.len()).position(|part| part == word).map(|at| from + at)
}

pub struct Scanner<'a> {
    pub data: &'a [u8],
    pub at: usize,
    /// Whether the rest of the line is for newer programs. Older ones take it for a comment.
    is_new: bool,
}

const DELIMITERS: &[u8] = b"()<>[]{}/%";

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b'\x0C' | b'\0')
}

impl<'a> Scanner<'a> {
    pub fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at, is_new: false }
    }

    /// The next word, and whether only newer programs see it.
    pub fn next(&mut self) -> Option<(Token<'a>, bool)> {
        loop {
            let byte = *self.data.get(self.at)?;
            let token = match byte {
                b'\r' | b'\n' => {
                    self.is_new = false;
                    self.at += 1;
                    continue;
                }
                b'%' if self.data.get(self.at + 1) == Some(&b'_') => {
                    self.is_new = true;
                    self.at += 2;
                    continue;
                }
                b')' | b'>' | b'{' | b'}' => {
                    self.at += 1;
                    continue;
                }
                _ if is_space(byte) => {
                    self.at += 1;
                    continue;
                }
                b'%' => Token::Comment(self.line()),
                b'(' => Token::Text(self.text()),
                b'<' => Token::Text(self.hex()),
                b'[' => {
                    self.at += 1;
                    Token::Open
                }
                b']' => {
                    self.at += 1;
                    Token::Close
                }
                b'/' => {
                    self.at += 1;
                    Token::Name(self.word())
                }
                _ => {
                    let word = self.word();
                    number(word).map_or(Token::Word(word), Token::Number)
                }
            };
            return Some((token, self.is_new));
        }
    }

    /// The rest of the line without its end.
    pub fn line(&mut self) -> &'a [u8] {
        self.take_until(|byte| matches!(byte, b'\r' | b'\n'))
    }

    /// Data on the lines that follow, each behind a percent sign.
    pub fn ascii_85(&mut self) -> Vec<u8> {
        let mut digits = Vec::new();
        self.line();
        loop {
            self.take_until(|byte| !is_space(byte));
            if self.data.get(self.at) != Some(&b'%') {
                break;
            }
            let line = &self.line()[1..];
            digits.extend(line);
            if line.ends_with(b"~>") {
                break;
            }
        }
        self.is_new = false;
        ascii_85(&digits)
    }

    fn word(&mut self) -> &'a [u8] {
        self.take_until(|byte| is_space(byte) || DELIMITERS.contains(&byte))
    }

    fn take_until(&mut self, is_end: impl Fn(u8) -> bool) -> &'a [u8] {
        let rest = &self.data[self.at..];
        let length = rest.iter().position(|byte| is_end(*byte)).unwrap_or(rest.len());
        self.at += length;
        &rest[..length]
    }

    fn hex(&mut self) -> Vec<u8> {
        self.at += 1;
        let digits = self.take_until(|byte| byte == b'>');
        self.at = (self.at + 1).min(self.data.len());
        ascii_hex(digits)
    }

    fn text(&mut self) -> Vec<u8> {
        self.at += 1;
        let (mut text, mut depth) = (Vec::new(), 0);
        while let Some(&byte) = self.data.get(self.at) {
            self.at += 1;
            match byte {
                b')' if depth == 0 => break,
                b')' => depth -= 1,
                b'(' => depth += 1,
                b'\\' => {
                    text.extend(self.escaped());
                    continue;
                }
                _ => {}
            }
            text.push(byte);
        }
        text
    }

    fn escaped(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.at)?;
        self.at += 1;
        Some(match byte {
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'b' => 8,
            b'f' => 12,
            b'\n' => return None,
            b'\r' => {
                self.at += usize::from(self.data.get(self.at) == Some(&b'\n'));
                return None;
            }
            b'0'..=b'7' => {
                let mut value = u32::from(byte - b'0');
                for _ in 0..2 {
                    let Some(digit @ b'0'..=b'7') = self.data.get(self.at) else { break };
                    value = value * 8 + u32::from(digit - b'0');
                    self.at += 1;
                }
                value as u8
            }
            _ => byte,
        })
    }
}

/// Keeps words like `inf` from being numbers.
fn number(word: &[u8]) -> Option<f64> {
    if !word.iter().all(|byte| byte.is_ascii_digit() || b"+-.eE".contains(byte)) {
        return None;
    }
    std::str::from_utf8(word).ok()?.parse().ok().filter(|number: &f64| number.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(data: &[u8]) -> Vec<(Token<'_>, bool)> {
        let mut scanner = Scanner::new(data, 0);
        std::iter::from_fn(|| scanner.next()).collect()
    }

    #[test]
    fn words_of_every_kind() {
        let number = Token::Number;
        let found = all(b"0 J -.5 w []0 d (a\\(b\\)\\101(c)) x 0/FreeUndo ,\r%AI5_Layer: 1\r\n<4142>`");
        let expected = vec![
            number(0.0),
            Token::Word(b"J"),
            number(-0.5),
            Token::Word(b"w"),
            Token::Open,
            Token::Close,
            number(0.0),
            Token::Word(b"d"),
            Token::Text(b"a(b)A(c)".to_vec()),
            Token::Word(b"x"),
            number(0.0),
            Token::Name(b"FreeUndo"),
            Token::Word(b","),
            Token::Comment(b"%AI5_Layer: 1"),
            Token::Text(b"AB".to_vec()),
            Token::Word(b"`"),
        ];
        assert_eq!(found, expected.into_iter().map(|token| (token, false)).collect::<Vec<_>>());
    }

    #[test]
    fn what_newer_programs_see_ends_with_the_line() {
        let found = all(b"1 6 50 0 %_BS\n%_2 Bs\n3 f");
        let new: Vec<_> = found.iter().map(|(_, is_new)| *is_new).collect();
        assert_eq!(new, [false, false, false, false, true, true, true, false, false]);
    }

    #[test]
    fn data_may_look_like_words() {
        let mut scanner = Scanner::new(b"/ASCII85Decode ,\n%_(oue\n%<+oue~>\n1", 0);
        scanner.next();
        assert_eq!(scanner.ascii_85().len(), 8);
        assert_eq!(scanner.next(), Some((Token::Number(1.0), false)));
    }

    #[test]
    fn open_ends_do_no_harm() {
        for data in [&b"(never closed"[..], b"<41", b"(a\\", b"/", b"%", b"%_", b"]])>>", b"inf nan - 1e999"] {
            all(data);
            Scanner::new(data, 0).ascii_85();
        }
    }
}
