//! What was read on the pages of a scan, for somebody who looks it over before it becomes a document.

use std::fs;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::media::Progress;
use crate::pdf::{self, Source};
use crate::reader::Reader;
use crate::text;
use crate::writing;

/// What is wished for pages that are read as pictures.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wish {
    /// Such as `en`. Without it that is found out.
    pub language: Option<String>,
    pub fixes: Vec<Fix>,
    /// Whether every line of a document ends where it does on the page, instead of where there is no more room.
    pub keeps_lines: bool,
}

/// What somebody wrote in the place of a word that was read. The place is that of [`Word`], in the same language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fix {
    pub page: usize,
    pub line: usize,
    pub word: usize,
    /// Without any the word goes.
    pub text: String,
}

impl FromStr for Fix {
    type Err = String;

    fn from_str(words: &str) -> std::result::Result<Self, String> {
        let wrong = || format!("{words} is not like 0:12:3=285.50");
        let (place, text) = words.split_once('=').ok_or_else(wrong)?;
        let place: Vec<usize> = place.split(':').map(str::parse).collect::<std::result::Result<_, _>>().map_err(|_| wrong())?;
        let [page, line, word] = place[..] else { return Err(wrong()) };
        Ok(Self { page, line, word, text: text.to_owned() })
    }
}

#[derive(Debug, Serialize)]
pub struct Seen {
    /// Those that can be read here.
    pub languages: Vec<String>,
    /// The pages that are pictures.
    pub pages: Vec<Page>,
}

/// A page once it stands upright, in points.
#[derive(Debug, Serialize)]
pub struct Page {
    /// Counted from 0, in the whole file.
    pub page: usize,
    pub width: f64,
    pub height: f64,
    pub language: String,
    /// The font its letters are nearest to. Empty when none is near.
    pub family: String,
    pub words: Vec<Word>,
    /// Ruled lines, each from the left, from the top, how wide and how high.
    pub rules: Vec<[f64; 4]>,
}

#[derive(Debug, Serialize)]
pub struct Word {
    pub line: usize,
    pub word: usize,
    pub text: String,
    /// What it may say too, when it was hard to read.
    pub other: Option<String>,
    pub left: f64,
    pub width: f64,
    /// Where its letters stand, from the top.
    pub base: f64,
    pub size: f64,
    #[serde(rename = "isBold")]
    pub is_bold: bool,
    /// Where it is in the picture of the page: from the left, from the top, how wide and how high, as shares of that.
    pub place: [f64; 4],
}

/// Whether the first page of a PDF is a picture of one.
pub fn is_scan(input: &Path) -> Result<bool> {
    let source = Source::open(fs::read(input)?)?;
    let page = pdf::written(&source, 0)?;
    Ok(page.pictures > 0.5 && text::is_a_picture(&page))
}

/// Reads the pages of a PDF that are pictures.
pub fn read(input: &Path, language: Option<&str>, progress: Progress) -> Result<Seen> {
    let pages = writing::seen_pdf(input, language, progress)?;
    let languages = if pages.is_empty() { Vec::new() } else { Reader::new()?.languages().to_vec() };
    Ok(Seen { languages, pages })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fix_is_read_from_words() {
        let fix = |page, line, word, text: &str| Ok(Fix { page, line, word, text: text.into() });
        assert_eq!("0:12:3=285.50".parse(), fix(0, 12, 3, "285.50"));
        assert_eq!("1:0:0=a=b".parse(), fix(1, 0, 0, "a=b"));
        assert_eq!("1:0:0=".parse(), fix(1, 0, 0, ""));
        assert!(["", "1:2=x", "1:2:3", "a:2:3=x", "1:2:3:4=x"].iter().all(|words| words.parse::<Fix>().is_err()));
    }
}
