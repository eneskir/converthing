//! What Illustrator notes about a drawing as a whole: lists of named values, one inside the other.

use super::scan::{Scanner, Token};

/// Deeper than any real list.
const DEEPEST: usize = 64;

#[derive(Debug, Default, PartialEq)]
pub enum Value {
    #[default]
    Other,
    Numbers(Vec<f64>),
    Text(Vec<u8>),
    Data(Vec<u8>),
    /// Lists without names have empty ones.
    List(Vec<(Vec<u8>, Value)>),
}

impl Value {
    fn items(&self) -> &[(Vec<u8>, Self)] {
        if let Self::List(items) = self { items } else { &[] }
    }

    pub fn values(&self) -> impl Iterator<Item = &Self> {
        self.items().iter().map(|(_, value)| value)
    }

    pub fn get(&self, name: &str) -> Option<&Self> {
        self.items().iter().find(|(key, _)| key == name.as_bytes()).map(|(_, value)| value)
    }

    pub fn numbers(&self) -> &[f64] {
        if let Self::Numbers(numbers) = self { numbers } else { &[] }
    }

    pub fn data(&self) -> Option<&[u8]> {
        if let Self::Data(data) = self { Some(data) } else { None }
    }

    /// The first value of this name at any depth.
    pub fn find(&self, name: &str) -> Option<&Self> {
        self.get(name).or_else(|| self.values().find_map(|value| value.find(name)))
    }
}

/// Reads up to the comment that begins with `end`.
pub fn read(scanner: &mut Scanner, end: &[u8]) -> Value {
    let mut open: Vec<Vec<(Vec<u8>, Value)>> = vec![Vec::new()];
    // What the current statement said so far, and the names in it.
    let (mut value, mut texts, mut kind) = (Value::Other, Vec::new(), &b""[..]);
    while let Some((token, _)) = scanner.next() {
        match token {
            Token::Comment(line) if line.starts_with(end) => break,
            Token::Comment(_) | Token::Open | Token::Close => {}
            Token::Number(number) => match &mut value {
                Value::Numbers(numbers) => numbers.push(number),
                value => *value = Value::Numbers(vec![number]),
            },
            Token::Text(text) => texts.push(text),
            Token::Name(b"ASCII85Decode") => value = Value::Data(scanner.ascii_85()),
            Token::Name(name) => kind = name,
            Token::Word(b":") if kind != b"Binary" && open.len() < DEEPEST => {
                open.push(Vec::new());
                (value, texts) = (Value::Other, Vec::new());
            }
            Token::Word(b";") if kind == b"Binary" => kind = b"",
            Token::Word(b";") if open.len() > 1 => {
                value = Value::List(open.pop().unwrap_or_default());
                (texts, kind) = (Vec::new(), b"");
            }
            Token::Word(b",") => {
                let name = texts.pop().unwrap_or_default();
                if let Some(text) = texts.pop() {
                    value = Value::Text(text);
                }
                // A list says so first whether it is to be remembered.
                if !(value == Value::Other && name.is_empty())
                    && let Some(list) = open.last_mut()
                {
                    list.push((name, std::mem::take(&mut value)));
                }
                (value, texts, kind) = (Value::Other, Vec::new(), b"");
            }
            Token::Word(_) => {}
        }
    }
    // Nothing follows the outermost list, not even a comma.
    if let Some(list) = open.last_mut() {
        list.push((Vec::new(), value));
    }
    while open.len() > 1 {
        let inside = open.pop().unwrap_or_default();
        if let Some(around) = open.last_mut() {
            around.push((Vec::new(), Value::List(inside)));
        }
    }
    Value::List(open.pop().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: &[u8] = b"%_/Document :\n%_/Dictionary :\n%_/Array :\n%_/Dictionary : /NotRecorded ,\n\
        %_(Artboard 1) /UnicodeString (Name) ,\n%_10 -20 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_; ,\n\
        %_/Dictionary :\n%_1 /Bool (On) ,\n%_; ,\n%_; (ArtboardArray) ,\n%_() /String (Empty) ,\n\
        %_/Binary : /ASCII85Decode ,\n%<+oue\n%~>\n%_; (Profile) ,\n%_7 /Int (Size) ,\n%_; /Recorded ,\n%_;\n%EndHere\n%_9 /Int (Late) ,\n";

    #[test]
    fn lists_inside_lists() {
        let all = read(&mut Scanner::new(DATA, 0), b"%EndHere");
        let boards: Vec<_> = all.find("ArtboardArray").unwrap().values().collect();
        assert_eq!(boards.len(), 2);
        assert_eq!(boards[0].get("Name"), Some(&Value::Text(b"Artboard 1".to_vec())));
        assert_eq!(boards[0].get("PositionPoint1").unwrap().numbers(), [10.0, -20.0]);
        assert_eq!(boards[1].get("On").unwrap().numbers(), [1.0]);
        assert_eq!(all.find("Empty"), Some(&Value::Text(Vec::new())));
        assert_eq!(all.find("Profile").and_then(Value::data).map(<[u8]>::len), Some(4));
        assert_eq!(all.find("Size").unwrap().numbers(), [7.0]);
        assert_eq!(all.find("Late"), None);
    }

    #[test]
    fn broken_lists_do_no_harm() {
        for end in 0..DATA.len() {
            read(&mut Scanner::new(&DATA[..end], 0), b"%EndHere");
        }
        read(&mut Scanner::new(&b"/A : ".repeat(100_000), 0), b"%EndHere");
        read(&mut Scanner::new(&b"; ".repeat(1000), 0), b"%EndHere");
    }
}
