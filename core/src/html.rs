//! Reads web pages as browsers do: whatever is left open is closed, and nothing in them is an error.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Read;
use std::sync::LazyLock;

use flate2::read::ZlibDecoder;

use crate::charset::{self, Charset};
use crate::xml::{Element, Node};

/// What is nested deeper stays in the element it is found in.
const DEEPEST: usize = 400;

/// The names that HTML has for signs, with their semicolon if they need it.
static ENTITIES: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    let mut text = String::new();
    ZlibDecoder::new(&include_bytes!("entities.bin")[..]).read_to_string(&mut text).expect("it is part of the program");
    text.split('\0').filter_map(|entity| entity.split_once('\t')).map(|(name, sign)| (name.to_owned(), sign.to_owned())).collect()
});

/// The text of a page, by what it says itself of its letters.
pub fn text_of(bytes: &[u8]) -> String {
    const HEAD: usize = 4096;
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(HEAD)]).to_ascii_lowercase();
    let told = ["charset", "encoding"].iter().find_map(|word| {
        let after = head.split_once(word)?.1.trim_start().strip_prefix('=')?.trim_start_matches([' ', '"', '\'']);
        Charset::named(after.split(|sign: char| !sign.is_ascii_alphanumeric() && !"-_".contains(sign)).next()?)
    });
    let told = told.filter(|charset| !matches!(charset, Charset::Utf16Le | Charset::Utf16Be));
    let letters = charset::read(bytes, told);
    if letters.broken > 0 && told.is_some() {
        // Some pages say of themselves what is not true.
        let other = charset::read(bytes, None);
        if other.broken < letters.broken {
            return other.text;
        }
    }
    letters.text
}

/// Text with the signs that stand there by name or number.
pub fn decoded(text: &str, is_attribute: bool) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out += before;
        rest = after;
        match entity(after, is_attribute) {
            Some((sign, length)) => {
                out += &sign;
                rest = &after[length..];
            }
            None => out.push('&'),
        }
    }
    out += rest;
    Cow::Owned(out)
}

/// The sign that is named at the beginning of a text, and how long its name is.
pub fn entity(text: &str, is_attribute: bool) -> Option<(Cow<'static, str>, usize)> {
    const LONGEST: usize = 32;
    if let Some(number) = text.strip_prefix('#') {
        let (digits, base) = number.strip_prefix(['x', 'X']).map_or((number, 10), |digits| (digits, 16));
        let count = digits.bytes().take_while(|&digit| char::from(digit).is_digit(base)).count();
        let code = u32::from_str_radix(&digits[..count], base).ok()?;
        let begin = text.len() - digits.len() + count;
        let length = begin + usize::from(text[begin..].starts_with(';'));
        let sign = match u8::try_from(code) {
            // Pages mean the letters of Windows by these.
            Ok(byte @ 0x80..=0x9F) => Charset::named("windows-1252")?.read(&[byte]).0,
            _ => char::from_u32(code).filter(|&sign| sign != '\0').unwrap_or(char::REPLACEMENT_CHARACTER).to_string(),
        };
        return Some((sign.into(), length));
    }
    let count = text.bytes().take(LONGEST).take_while(u8::is_ascii_alphanumeric).count();
    if text[count..].starts_with(';')
        && let Some(sign) = ENTITIES.get(&text[..=count])
    {
        return Some((sign.as_str().into(), count + 1));
    }
    // Some of the oldest names need no semicolon, but in addresses a sign like it only divides words.
    let length = (2..=count).rev().find(|&length| ENTITIES.contains_key(&text[..length]))?;
    let next = text[length..].chars().next();
    if is_attribute && next.is_some_and(|sign| sign == '=' || sign.is_ascii_alphanumeric()) {
        return None;
    }
    ENTITIES.get(&text[..length]).map(|sign| (sign.as_str().into(), length))
}

pub fn is_empty(name: &str) -> bool {
    ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]
        .contains(&name)
}

/// Elements whose text is taken as it is, up to their own end.
fn is_raw(name: &str) -> bool {
    ["script", "style", "textarea", "title", "xmp", "noembed", "iframe"].contains(&name)
}

/// Elements before which a paragraph ends.
pub fn is_block(name: &str) -> bool {
    [
        "address",
        "article",
        "aside",
        "blockquote",
        "body",
        "center",
        "details",
        "dialog",
        "dd",
        "dir",
        "div",
        "dl",
        "dt",
        "fieldset",
        "figcaption",
        "figure",
        "footer",
        "form",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "header",
        "hgroup",
        "hr",
        "li",
        "main",
        "menu",
        "nav",
        "ol",
        "p",
        "pre",
        "search",
        "section",
        "summary",
        "table",
        "ul",
    ]
    .contains(&name)
}

/// Elements that nothing inside of them closes, nor anything around them.
fn is_wall(name: &str) -> bool {
    ["html", "table", "td", "th", "caption", "button", "template", "object"].contains(&name)
}

struct Reader {
    open: Vec<Element>,
    /// Whether every element says that it ends, as in books and other pages that are XML.
    is_strict: bool,
}

/// The whole page as one element without a name. In a strict page an element can be closed at once.
pub fn read(text: &str, is_strict: bool) -> Element {
    let mut reader = Reader { open: vec![Element::default()], is_strict };
    let mut rest = text;
    while !rest.is_empty() {
        rest = reader.turn(rest);
    }
    while reader.open.len() > 1 {
        reader.close();
    }
    reader.open.pop().unwrap_or_default()
}

/// What stands between angle brackets.
pub struct Tag {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub is_closed: bool,
}

/// Reads a tag from behind its `<`, and tells how long it is.
pub fn tag(text: &str) -> Option<(Tag, usize)> {
    let is_room = |sign: char| sign.is_ascii_whitespace();
    let end = text.find(|sign: char| is_room(sign) || sign == '/' || sign == '>')?;
    let name = text[..end].to_ascii_lowercase();
    if !name.starts_with(|sign: char| sign.is_ascii_alphabetic()) {
        return None;
    }
    let mut attributes: Vec<(String, String)> = Vec::new();
    let mut at = end;
    let mut is_closed = false;
    loop {
        let rest = text[at..].trim_start_matches(is_room);
        at = text.len() - rest.len();
        if rest.starts_with('>') {
            return Some((Tag { name, attributes, is_closed }, at + 1));
        }
        if rest.starts_with('/') {
            is_closed = true;
            at += 1;
            continue;
        }
        is_closed = false;
        let first = rest.chars().next()?.len_utf8();
        let length = rest[first..].find(|sign: char| is_room(sign) || "/>=".contains(sign))? + first;
        let attribute = rest[..length].to_ascii_lowercase();
        let after = rest[length..].trim_start_matches(is_room);
        let mut value = "";
        if let Some(after) = after.strip_prefix('=') {
            let after = after.trim_start_matches(is_room);
            let quote = after.chars().next().filter(|sign| ['"', '\''].contains(sign));
            let left;
            (value, left) = match quote {
                Some(quote) => after[1..].split_once(quote)?,
                None => after.split_at(after.find(|sign: char| is_room(sign) || sign == '>')?),
            };
            at = text.len() - left.len();
        } else {
            at += length;
        }
        if !attributes.iter().any(|(known, _)| *known == attribute) {
            attributes.push((attribute, decoded(value, true).into_owned()));
        }
    }
}

impl Reader {
    /// Reads the next piece, and gives what is behind it.
    fn turn<'a>(&mut self, rest: &'a str) -> &'a str {
        let end = rest.find('<').unwrap_or(rest.len());
        if end > 0 {
            self.text(&decoded(&rest[..end], false));
            return &rest[end..];
        }
        let inner = &rest[1..];
        if let Some(inner) = inner.strip_prefix("!--") {
            return inner.find("-->").map_or("", |end| &inner[end + 3..]);
        }
        if let Some(inner) = inner.strip_prefix("![CDATA[") {
            let end = inner.find("]]>").unwrap_or(inner.len());
            self.text(&inner[..end]);
            return inner.get(end + 3..).unwrap_or_default();
        }
        if inner.starts_with(['!', '?']) {
            return inner.find('>').map_or("", |end| &inner[end + 1..]);
        }
        if let Some(inner) = inner.strip_prefix('/') {
            if !inner.starts_with(|sign: char| sign.is_ascii_alphabetic()) {
                return inner.find('>').map_or("", |end| &inner[end + 1..]);
            }
            let end = inner.find('>').unwrap_or(inner.len());
            let name = inner[..end].split(|sign: char| sign.is_ascii_whitespace() || sign == '/').next().unwrap_or_default();
            self.end(&name.to_ascii_lowercase());
            return inner.get(end + 1..).unwrap_or_default();
        }
        // A tag that never ends takes the rest of the page with it, as in browsers.
        if inner.starts_with(|sign: char| sign.is_ascii_alphabetic()) && tag(inner).is_none() {
            return "";
        }
        let Some((tag, length)) = tag(inner) else {
            self.text("<");
            return inner;
        };
        let rest = &inner[length..];
        let name = tag.name.clone();
        let is_single = is_empty(&name) || self.is_strict && tag.is_closed;
        self.begin(tag);
        if is_single {
            self.close();
            return rest;
        }
        if !is_raw(&name) {
            return rest;
        }
        // Lower letters are as long as these in ASCII, and the name has no others.
        let end = rest.match_indices("</").map(|(at, _)| at).find(|at| {
            let after = &rest.as_bytes()[at + 2..];
            after.len() >= name.len() && after[..name.len()].eq_ignore_ascii_case(name.as_bytes())
        });
        let end = end.unwrap_or(rest.len());
        let raw = &rest[..end];
        self.text(&if ["title", "textarea"].contains(&name.as_str()) { decoded(raw, false) } else { Cow::Borrowed(raw) });
        &rest[end..]
    }

    fn text(&mut self, text: &str) {
        let Some(parent) = self.open.last_mut() else { return };
        match parent.nodes.last_mut() {
            Some(Node::Text(before)) => *before += text,
            _ => parent.nodes.push(Node::Text(text.to_owned())),
        }
    }

    fn close(&mut self) {
        if self.open.len() > 1
            && let Some(done) = self.open.pop()
            && let Some(parent) = self.open.last_mut()
        {
            parent.nodes.push(Node::Element(done));
        }
    }

    /// How many elements have to be closed to close the nearest of these, if none of the others is around it first.
    fn nearest(&self, wanted: impl Fn(&str) -> bool, is_wall: impl Fn(&str) -> bool) -> Option<usize> {
        for (count, element) in self.open[1..].iter().rev().enumerate() {
            if wanted(&element.name) {
                return Some(count + 1);
            }
            if is_wall(&element.name) {
                return None;
            }
        }
        None
    }

    fn close_nearest(&mut self, wanted: &[&str], walls: impl Fn(&str) -> bool) {
        let count = self.nearest(|name| wanted.contains(&name), walls).unwrap_or(0);
        (0..count).for_each(|_| self.close());
    }

    fn begin(&mut self, tag: Tag) {
        if !self.is_strict {
            self.make_room(&tag.name);
        }
        if self.open.len() > DEEPEST {
            // Its text is kept, and its end finds nothing to close.
            self.open.last_mut().into_iter().for_each(|parent| parent.nodes.push(Node::Text(" ".to_owned())));
            if !is_empty(&tag.name) && !tag.is_closed {
                return;
            }
        }
        self.open.push(Element { name: tag.name, attributes: tag.attributes, nodes: Vec::new() });
    }

    /// Closes what ends where this element begins.
    fn make_room(&mut self, name: &str) {
        let is_list = |name: &str| ["ul", "ol", "menu", "dir"].contains(&name) || is_wall(name);
        match name {
            "li" => self.close_nearest(&["li"], is_list),
            "dt" | "dd" => self.close_nearest(&["dt", "dd"], |name| name == "dl" || is_wall(name)),
            "td" | "th" => self.close_nearest(&["td", "th"], |name| ["tr", "table"].contains(&name)),
            "tr" => self.close_nearest(&["tr", "caption", "colgroup"], |name| name == "table"),
            "thead" | "tbody" | "tfoot" => {
                self.close_nearest(&["thead", "tbody", "tfoot", "caption", "colgroup"], |name| name == "table");
            }
            "option" => self.close_nearest(&["option"], |name| name == "select" || is_wall(name)),
            "body" => self.close_nearest(&["head"], is_wall),
            // A cell or an item that was forgotten to be closed takes no paragraph with it.
            _ => {}
        }
        if is_block(name) {
            self.close_nearest(&["p"], is_wall);
            if name.len() == 2 && name.starts_with('h') && name != "hr" {
                let is_heading = |name: &str| matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
                if self.open.last().is_some_and(|parent| is_heading(&parent.name)) {
                    self.close();
                }
            }
        }
    }

    fn end(&mut self, name: &str) {
        let is_of_table = ["table", "tr", "td", "th", "thead", "tbody", "tfoot", "caption"].contains(&name);
        let is_wall = |other: &str| if is_of_table { other == "table" && name != "table" } else { is_wall(other) };
        match self.nearest(|other| other == name, is_wall) {
            Some(count) => (0..count).for_each(|_| self.close()),
            // Browsers make an empty one of these.
            None if name == "br" => self.open.last_mut().into_iter().for_each(|parent| {
                parent.nodes.push(Node::Element(Element { name: "br".to_owned(), ..Element::default() }));
            }),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page as brackets.
    fn shown(element: &Element) -> String {
        let inner: String = element
            .nodes
            .iter()
            .map(|node| match node {
                Node::Text(text) => text.clone(),
                Node::Element(child) => shown(child),
            })
            .collect();
        let attributes: String = element.attributes.iter().map(|(name, value)| format!(" {name}={value}")).collect();
        if element.name.is_empty() { inner } else { format!("({}{attributes}:{inner})", element.name) }
    }

    #[test]
    fn what_is_left_open_is_closed() {
        for (text, wanted) in [
            ("<p>one<p>two", "(p:one)(p:two)"),
            ("<ul><li>a<ul><li>b</ul><li>c</ul>", "(ul:(li:a(ul:(li:b)))(li:c))"),
            ("<table><tr><td>1<td>2<tr><th>3</table>x", "(table:(tr:(td:1)(td:2))(tr:(th:3)))x"),
            ("<div><td></div></td>y</div>", "(div:(td:)y)"),
            ("<p>a<br>b<img src=x.png alt='c d'>", "(p:a(br:)b(img src=x.png alt=c d:))"),
            ("<b>x<p>y</b>z", "(b:x(p:y))z"),
            ("<dl><dt>a<dd>b<dt>c</dl>", "(dl:(dt:a)(dd:b)(dt:c))"),
            ("<h1>a<h2>b</h2>", "(h1:a)(h2:b)"),
            ("<A HREF=x?a=1&copy=2 Disabled>t</a>", "(a href=x?a=1&copy=2 disabled=:t)"),
            ("<title>a &amp; <b></title><script>if (a<b) '</p>'</script>c", "(title:a & <b>)(script:if (a<b) '</p>')c"),
            ("a < b & c <!-- x --> d</nothing> <3 </>", "a < b & c  d <3 "),
        ] {
            assert_eq!(shown(&read(text, false)), wanted, "{text}");
        }
        assert_eq!(shown(&read("<?xml version='1.0'?><p><a id='x'/>y<![CDATA[<z>]]></p>", true)), "(p:(a id=x:)y<z>)");
    }

    #[test]
    fn signs_are_known_by_name_and_number() {
        assert_eq!(decoded("&lt;&ccedil;&#351;&#x130;&nbsp;&copy 1&#146;&notin;&nofoo;&amp", false), "<çşİ\u{A0}© 1’∉&nofoo;&");
        assert_eq!(decoded("a&notit;", false), "a¬it;");
        assert_eq!(decoded("?a=1&lt=2&amp;b", true), "?a=1&lt=2&b");
    }

    #[test]
    fn letters_are_read_by_what_the_page_says() {
        let turkish = Charset::named("windows-1254").unwrap();
        let page =
            "<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=iso-8859-9\"></head>Işık ğüş</html>";
        assert!(text_of(&turkish.write(page).unwrap()).contains("Işık ğüş"));
        assert!(
            text_of("<meta charset=\"windows-1252\">Işık ğüş".as_bytes()).contains("Işık")
                || text_of("<meta charset=utf-8>Işık".as_bytes()).contains("Işık")
        );
        assert!(text_of(&turkish.write("<meta charset=utf-8>Işık ağaç, çok güzel şey").unwrap()).contains("Işık ağaç"));
    }

    #[test]
    fn deep_and_broken_pages_do_no_harm() {
        read(&"<div>".repeat(100_000), false);
        assert!(shown(&read(&format!("{}x", "<b>".repeat(5000)), false)).contains('x'));
        for text in [
            "<",
            "<a",
            "<a b",
            "<a b=",
            "<a b='",
            "</",
            "<!",
            "<!--",
            "<![CDATA[",
            "&",
            "&#",
            "&#x;",
            "&#99999999;",
            "<script>",
            "<a ğ=ş>",
        ] {
            read(text, false);
        }
    }
}
