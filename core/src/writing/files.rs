//! Written documents on their way from one kind of file into another, without a program of Office.

use std::fs::{self, File};
use std::io::BufWriter;
use std::ops::ControlFlow;
use std::path::Path;

use super::docx::{self, Ready};
use super::picture::Picture;
use super::{
    Align, BROKEN_LETTERS, Block, Document, Source, What, epub, kindle, markdown, odt, page, pdf, rtf, slides, text_of, txt, web,
};
use crate::error::{Error, Result};
use crate::html;
use crate::kind::Kind;
use crate::mail;
use crate::media::{self, Progress};
use crate::parts;
use crate::place::Part;
use crate::scanned::Wish;

/// Said where what runs over and below the pages is left out.
const EDGES: &str = "headers, footers and page numbers are not in it";
const FAR: &str = "pictures from the internet are not in it, only their addresses";
const MISSING: &str = "pictures that the file names but that do not lie beside it are missing";

const UNSEEN: &str = "pictures that could not be read are not in it";

const READ: [Kind; 8] = [Kind::Docx, Kind::Odt, Kind::Epub, Kind::Mobi, Kind::Rtf, Kind::Html, Kind::Md, Kind::Txt];
const WRITTEN: [Kind; 7] = [Kind::Docx, Kind::Odt, Kind::Epub, Kind::Rtf, Kind::Html, Kind::Md, Kind::Txt];

/// Of what is shown on slides, only the text is a document.
const SHOWN: [Kind; 2] = [Kind::Pptx, Kind::Odp];

const FLOWS_ANEW: &str = "the text is laid out again, so lines and pages may end in other places";

/// Of a page that is painted, the parts of its text are found again.
const PAINTED: [Kind; 2] = [Kind::Pdf, Kind::Ai];

pub fn can(from: Kind, to: Kind) -> bool {
    from != to && READ.contains(&from) && WRITTEN.contains(&to)
        || SHOWN.contains(&from) && matches!(to, Kind::Md | Kind::Txt)
        || PAINTED.contains(&from) && to == Kind::Md
        || from == Kind::Pdf && matches!(to, Kind::Docx | Kind::Odt | Kind::Rtf | Kind::Html | Kind::Epub)
        || mail::is(from) && WRITTEN.contains(&to)
}

/// Markdown has its pictures beside it.
pub fn can_be_several(from: Kind, to: Kind) -> bool {
    to == Kind::Md && from != Kind::Txt && can(from, to)
}

/// A document, read, and the kind it becomes.
pub struct Writing {
    document: Document,
    to: Kind,
    /// The page of a letter that becomes a page, as it was sent.
    page: Option<String>,
}

impl Writing {
    pub fn open(input: &Path, from: Kind, to: Kind, progress: Progress) -> Result<Self> {
        Self::open_as(input, from, to, &Wish::default(), progress)
    }

    /// The same, with what somebody wishes for pages that are read as pictures.
    pub fn open_as(input: &Path, from: Kind, to: Kind, wish: &Wish, progress: Progress) -> Result<Self> {
        Self::read(input, (from, to), wish, progress, false)
    }

    pub fn for_name(input: &Path, from: Kind, progress: Progress) -> Result<Document> {
        Self::read(input, (from, Kind::Txt), &Wish::default(), progress, true).map(Self::into_document)
    }

    fn read(input: &Path, (from, to): (Kind, Kind), wish: &Wish, progress: Progress, for_name: bool) -> Result<Self> {
        if matches!(from, Kind::Pdf | Kind::Ai | Kind::Eps) {
            let mut document = pdf::read_as(input, wish, progress)?;
            if matches!(to, Kind::Docx | Kind::Odt | Kind::Rtf) {
                document.lose(FLOWS_ANEW);
                if document.setting.edges.iter().any(|edge| !edge.lines.is_empty()) {
                    document.losses.retain(|loss| loss != EDGES);
                }
            } else {
                // Those have no pages.
                document.forget_places();
            }
            return if document.blocks.is_empty() { Err(Error::Lacks("text")) } else { Ok(Self { document, to, page: None }) };
        }
        if mail::is(from) {
            let own = if to == Kind::Html { mail::own_page(input, from)? } else { None };
            if let Some((page, losses)) = own {
                return Ok(Self { document: Document { losses, ..Document::default() }, to, page: Some(page) });
            }
            let mut document = mail::document(input, from, progress)?;
            if document.blocks.is_empty() {
                return Err(Error::Lacks("text"));
            }
            document.tell_missing_pictures(matches!(to, Kind::Html | Kind::Md));
            return Ok(Self { document, to, page: None });
        }
        let bytes = parts::whole(input)?;
        let folder = input.parent().unwrap_or(Path::new(""));
        let find = |address: &str| {
            if for_name { None } else { Picture::of_address(address).or_else(|| Picture::beside(folder, address)) }
        };
        let mut losses = Vec::new();
        let mut document = match from {
            Kind::Html => {
                let text = html::text_of(&bytes);
                if text.contains(char::REPLACEMENT_CHARACTER) {
                    losses.push(BROKEN_LETTERS.to_owned());
                }
                page::read(&text, &find)
            }
            Kind::Md => markdown::read(&text_of(&bytes, &mut losses), &find),
            Kind::Docx => docx::read(bytes)?,
            Kind::Odt => odt::read(bytes)?,
            Kind::Odp => odt::read_slides(bytes)?,
            Kind::Pptx => slides::read(bytes)?,
            Kind::Epub => epub::read(bytes)?,
            Kind::Mobi => kindle::read(&bytes)?,
            Kind::Rtf => rtf::read(&bytes)?,
            _ => txt::read(&text_of(&bytes, &mut losses)),
        };
        losses.append(&mut document.losses);
        document.losses = losses;
        if document.blocks.is_empty() && !for_name {
            return Err(Error::Lacks("text"));
        }
        document.tell_missing_pictures(matches!(to, Kind::Html | Kind::Md));
        Ok(Self { document, to, page: None })
    }

    pub fn into_document(self) -> Document {
        self.document
    }

    /// How many files it becomes.
    pub fn count(&self) -> usize {
        if self.to == Kind::Md { 1 + self.document.pictures.len() } else { 1 }
    }

    /// Writes one file with everything in it.
    pub fn write_first(&self, output: &Path, name: &str) -> Result<Vec<String>> {
        let document = &self.document;
        let (text, losses) = match self.to {
            Kind::Html => (self.page.clone().unwrap_or_else(|| web::whole(document, name)), Vec::new()),
            Kind::Md => markdown::write(document, &|at| document.pictures.get(at).map(Picture::address).unwrap_or_default()),
            Kind::Docx => {
                let (pictures, mut losses) = self.ready(output, &[Kind::Png, Kind::Jpeg, Kind::Gif, Kind::Bmp, Kind::Tiff]);
                losses.extend(docx::write(document, name, &pictures, BufWriter::new(File::create(output)?))?);
                return Ok(self.with_losses(losses));
            }
            Kind::Odt => {
                let (pictures, losses) = self.ready(output, &[Kind::Png, Kind::Jpeg, Kind::Gif, Kind::Bmp, Kind::Tiff]);
                odt::write(document, name, &pictures, BufWriter::new(File::create(output)?))?;
                return Ok(self.with_losses(losses));
            }
            Kind::Epub => {
                let (ready, losses) = self.ready(output, &epub::SHOWN);
                let sizes = document.pictures.iter().map(|picture| picture.size);
                let one =
                    |(ready, size): (Option<Ready>, _)| ready.map(|ready| Picture { kind: ready.kind, bytes: ready.bytes, size });
                let pictures: Vec<Option<Picture>> = ready.into_iter().zip(sizes).map(one).collect();
                epub::write(document, name, &pictures, BufWriter::new(File::create(output)?))?;
                return Ok(self.with_losses(losses));
            }
            Kind::Rtf => {
                let (pictures, mut losses) = self.ready(output, &[Kind::Png, Kind::Jpeg]);
                let (text, more) = rtf::write(document, name, &pictures);
                losses.extend(more);
                (text, losses)
            }
            // As Windows ends its lines.
            _ => {
                let (text, losses) = txt::write(document);
                (text.replace('\n', "\r\n"), losses)
            }
        };
        fs::write(output, text)?;
        Ok(self.with_losses(losses))
    }

    /// The pictures in kinds that the result can hold. Others become PNG, and drawings of lines stay beside that.
    fn ready(&self, output: &Path, kinds: &[Kind]) -> (Vec<Option<Ready>>, Vec<&'static str>) {
        let pictures = self.document.pictures.iter().map(|picture| {
            if kinds.contains(&picture.kind) {
                return Some(Ready { kind: picture.kind, bytes: picture.bytes.clone(), drawing: None });
            }
            let bytes = as_png(picture, output).ok()?;
            let drawing = (picture.kind == Kind::Svg && self.to != Kind::Rtf).then(|| picture.bytes.clone());
            Some(Ready { kind: Kind::Png, bytes, drawing })
        });
        let pictures: Vec<Option<Ready>> = pictures.collect();
        let losses = if pictures.iter().any(Option::is_none) { vec![UNSEEN] } else { Vec::new() };
        (pictures, losses)
    }

    /// Writes the text and its pictures into a folder.
    pub fn write_all(&self, folder: &Path, name: &str) -> Result<Vec<String>> {
        let pictures = &self.document.pictures;
        let named = |at: usize| pictures.get(at).map(|picture| format!("{name}-{}.{}", at + 1, picture.ending()));
        for (at, picture) in pictures.iter().enumerate() {
            fs::write(folder.join(named(at).unwrap_or_default()), &picture.bytes)?;
        }
        let (text, losses) = markdown::write(&self.document, &|at| named(at).unwrap_or_default());
        fs::write(folder.join(format!("{name}.md")), text)?;
        Ok(self.with_losses(losses))
    }

    fn with_losses(&self, more: Vec<&'static str>) -> Vec<String> {
        self.document.losses.iter().cloned().chain(more.into_iter().map(str::to_owned)).collect()
    }
}

/// The picture as PNG, made beside the result.
fn as_png(picture: &Picture, output: &Path) -> Result<Vec<u8>> {
    let from = Part::of(&output.with_added_extension(picture.ending()))?;
    let to = Part::of(&output.with_added_extension("png"))?;
    fs::write(&from.0, &picture.bytes)?;
    media::convert(&from.0, picture.kind, Kind::Png, media::Bounds::None, &to.0, &|_| ControlFlow::Continue(()))?;
    Ok(fs::read(&to.0)?)
}

impl Document {
    /// Pictures are as large as their own dots then, and lines begin where all do.
    fn forget_places(&mut self) {
        fn settle(blocks: &mut [Block]) {
            for block in blocks {
                match block {
                    Block::Heading { align, .. } | Block::Paragraph { align, .. } => *align = Align::Usual,
                    Block::List(list) => list.items.iter_mut().for_each(|item| settle(&mut item.blocks)),
                    Block::Quote(inner) => settle(inner),
                    _ => {}
                }
            }
        }
        settle(&mut self.blocks);
        self.change_words(&mut |words| {
            for piece in words {
                if let What::Picture(shown) = &mut piece.what {
                    shown.size = (None, None);
                }
            }
        });
    }

    /// Where an address stays an address, a picture of the internet is still seen.
    fn tell_missing_pictures(&mut self, are_kept: bool) {
        let (mut has_far, mut has_missing) = (false, false);
        for piece in self.all_blocks().flat_map(super::Block::words) {
            if let What::Picture(shown) = &piece.what
                && let Source::Address(address) = &shown.source
            {
                let is_far = address.contains("://") || address.starts_with("//");
                has_far |= is_far;
                has_missing |= !is_far;
            }
        }
        if has_far && !are_kept {
            self.lose(FAR);
        }
        if has_missing {
            self.lose(MISSING);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const TEXT: &str = include_str!("sample.md");

    fn ready(document: &Document) -> Vec<Option<Ready>> {
        let of = |picture: &Picture| Some(Ready { kind: picture.kind, bytes: picture.bytes.clone(), drawing: None });
        document.pictures.iter().map(of).collect()
    }

    fn shown(document: &Document) -> String {
        markdown::write(document, &|at| document.pictures[at].address()).0
    }

    fn document() -> Document {
        markdown::read(TEXT, &Picture::of_address)
    }

    #[test]
    fn word_keeps_everything_that_markdown_knows() {
        let document = document();
        assert_eq!(shown(&document), TEXT.replace("\r\n", "\n"));
        let mut out = Cursor::new(Vec::new());
        assert!(docx::write(&document, "a", &ready(&document), &mut out).unwrap().is_empty());
        let back = docx::read(out.into_inner()).unwrap();
        assert_eq!(shown(&back), shown(&document));
        assert!(back.losses.is_empty(), "{:?}", back.losses);
    }

    #[test]
    fn open_documents_keep_everything_that_markdown_knows() {
        let document = document();
        let mut out = Cursor::new(Vec::new());
        odt::write(&document, "a", &ready(&document), &mut out).unwrap();
        let back = odt::read(out.into_inner()).unwrap();
        assert_eq!(shown(&back), shown(&document));
        assert!(back.losses.is_empty(), "{:?}", back.losses);
    }

    #[test]
    fn books_keep_everything_that_markdown_knows() {
        let document = document();
        let mut out = Cursor::new(Vec::new());
        let pictures: Vec<_> = document.pictures.iter().cloned().map(Some).collect();
        epub::write(&document, "a", &pictures, &mut out).unwrap();
        let back = epub::read(out.into_inner()).unwrap();
        assert_eq!(shown(&back), shown(&document));
        assert!(back.losses.is_empty(), "{:?}", back.losses);
    }

    #[test]
    fn rich_text_keeps_everything_that_markdown_knows() {
        let document = document();
        let (text, losses) = rtf::write(&document, "a", &ready(&document));
        assert!(text.is_ascii() && losses.is_empty());
        let back = rtf::read(text.as_bytes()).unwrap();
        assert_eq!(shown(&back), shown(&document));
        assert!(back.losses.is_empty(), "{:?}", back.losses);
    }
}
