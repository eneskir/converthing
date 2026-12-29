//! What of a document is read out, in which parts, and how long it is quiet between them.

use crate::writing::{self, Block, Document, List, Marker, Table, What};

pub const NO_CODE: &str = "program text is not read out";
pub const NO_NOTES: &str = "footnotes are not read out";
pub const NO_PICTURES: &str = "pictures are not read out";

/// Read without a break.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub text: String,
    /// How long it is quiet behind it, in thousandths of a second.
    pub rest: u32,
    /// The name of the chapter that begins here.
    pub chapter: Option<String>,
}

const AFTER_HEADING: u32 = 700;
const AFTER_PARAGRAPH: u32 = 450;
const AFTER_ITEM: u32 = 300;
const AFTER_SENTENCE: u32 = 250;

/// The parts of a document in their order, and what is left out.
pub fn of(document: &Document, title: &str) -> (Vec<Said>, Vec<&'static str>) {
    let mut out = Script::default();
    for chapter in writing::chapters(document, title) {
        let begin = out.parts.len();
        out.blocks(chapter.blocks, AFTER_PARAGRAPH);
        if let Some(first) = out.parts.get_mut(begin) {
            first.chapter = Some(chapter.title);
        }
    }
    let lost = [(out.has_code, NO_CODE), (!document.notes.is_empty(), NO_NOTES), (out.has_pictures, NO_PICTURES)];
    (out.parts, lost.into_iter().filter(|(is_lost, _)| *is_lost).map(|(_, what)| what).collect())
}

#[derive(Default)]
struct Script {
    parts: Vec<Said>,
    has_code: bool,
    has_pictures: bool,
}

impl Script {
    fn say(&mut self, text: &str, rest: u32) {
        // So long a voice takes a part at once.
        const MOST: usize = 1500;
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.contains(char::is_alphanumeric) {
            return;
        }
        let mut pieces = pieces(&text, MOST).into_iter().peekable();
        while let Some(piece) = pieces.next() {
            let rest = if pieces.peek().is_some() { AFTER_SENTENCE } else { rest };
            self.parts.push(Said { text: piece.to_owned(), rest, chapter: None });
        }
    }

    fn words(&mut self, words: &[writing::Piece]) -> String {
        self.has_pictures |= words.iter().any(|piece| matches!(piece.what, What::Picture(_)));
        let seen: Vec<_> = words.iter().filter(|piece| !matches!(piece.what, What::Picture(_))).cloned().collect();
        writing::plain(&seen)
    }

    fn blocks(&mut self, blocks: &[Block], rest: u32) {
        for block in blocks {
            match block {
                Block::Heading { words, .. } => {
                    let text = self.words(words);
                    self.say(&text, AFTER_HEADING);
                }
                Block::Paragraph { words, .. } => {
                    let text = self.words(words);
                    self.say(&text, rest);
                }
                Block::List(list) => self.list(list),
                Block::Quote(blocks) => self.blocks(blocks, rest),
                Block::Code { .. } => self.has_code = true,
                Block::Table(table) => self.table(table),
                Block::Rule => {}
            }
        }
    }

    fn list(&mut self, list: &List) {
        for (number, item) in (list.first..).zip(&list.items) {
            let begin = self.parts.len();
            self.blocks(&item.blocks, AFTER_ITEM);
            if list.marker != Marker::Dot
                && let Some(first) = self.parts.get_mut(begin)
            {
                first.text = format!("{}. {}", list.marker.shown(number), first.text);
            }
        }
    }

    /// Row by row, with a comma between the cells.
    fn table(&mut self, table: &Table) {
        let title = self.words(&table.title);
        self.say(&title, AFTER_PARAGRAPH);
        for row in &table.rows {
            let mut inside = Self::default();
            for field in row {
                inside.blocks(&field.blocks, 0);
            }
            self.has_code |= inside.has_code;
            self.has_pictures |= inside.has_pictures;
            let text = inside.parts.iter().map(|part| part.text.trim_end_matches(['.', ','])).collect::<Vec<_>>().join(", ");
            self.say(&text, AFTER_ITEM);
        }
    }
}

/// The text in pieces of at most so many bytes, each ending where a sentence does, or a word when none does.
fn pieces(mut text: &str, most: usize) -> Vec<&str> {
    let mut out = Vec::new();
    while text.len() > most {
        let end = text.floor_char_boundary(most);
        let sentence = |(at, sign): (usize, char)| {
            let after = at + sign.len_utf8();
            let is_end = matches!(sign, '。' | '！' | '？')
                || matches!(sign, '.' | '!' | '?' | '…' | ';') && text[after..].starts_with(' ');
            is_end.then_some(after)
        };
        let cut = text[..end]
            .char_indices()
            .rev()
            .find_map(sentence)
            .or_else(|| text[..end].rfind(' '))
            .filter(|&at| at > 0)
            .unwrap_or(end);
        out.push(text[..cut].trim());
        text = text[cut..].trim_start();
    }
    out.push(text);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_is_read_in_its_order() {
        let text = "# One\n\nHello **you**.\n\n3. Tea\n4. Milk\n\n---\n\n# Two\n\n| Name | Age |\n|---|---|\n| Ada | 36 |\n\n```\nx = 1\n```\n\n![a cat](cat.png)\n";
        let document = writing::read_markdown(text, &|_| None);
        let (said, lost) = of(&document, "book");
        let texts: Vec<&str> = said.iter().map(|part| &part.text[..]).collect();
        assert_eq!(texts, ["One", "Hello you.", "3. Tea", "4. Milk", "Two", "Name, Age", "Ada, 36"]);
        let chapters: Vec<_> = said.iter().filter_map(|part| part.chapter.as_deref()).collect();
        assert_eq!(chapters, ["One", "Two"]);
        assert_eq!(lost, [NO_CODE, NO_PICTURES]);
    }

    #[test]
    fn long_text_is_cut_between_sentences() {
        assert_eq!(pieces("One two. Three four. Five", 12), ["One two.", "Three four.", "Five"]);
        assert_eq!(pieces("aaaa bbbb cccc", 10), ["aaaa bbbb", "cccc"]);
        assert_eq!(pieces("ğğğğ", 5), ["ğğ", "ğğ"]);
        assert_eq!(pieces("一二。三四。五", 12), ["一二。", "三四。五"]);
    }
}
