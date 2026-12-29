//! What somebody copied, as a file in a folder.

mod dib;
mod page;

use std::fs::{self, File};
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

pub use tether::clipboard;
use tether::clipboard::{Clipboard, Form, files};

use crate::convert::{Goal, Job, Report, convert, stem};
use crate::document::Loss;
use crate::error::{Error, Result, guarded};
use crate::kind::Kind;
use crate::media::{self, Progress};
use crate::place::Part;
use crate::writing::Writing;

/// What was copied, taken from the clipboard, so that others get at that again.
#[derive(Debug, PartialEq)]
pub enum Copied {
    /// The bytes of a picture file.
    Picture(Vec<u8>),
    Files(Vec<PathBuf>),
    Words(String),
    /// A text that says how it looks, as the bytes of a file of this kind.
    Styled(Kind, Vec<u8>),
}

/// What a result is called that has no name yet, without its ending.
#[derive(Clone, Copy)]
pub struct Names<'a> {
    pub picture: &'a str,
    pub text: &'a str,
}

impl Copied {
    /// Takes only what a file of the kind `to` can be made of.
    pub fn take(clipboard: &impl Clipboard, to: Kind) -> Result<Self> {
        let forms = clipboard.forms();
        if to == Kind::Txt {
            return Self::text(clipboard, &forms).ok_or(Error::NotCopied("text"));
        }
        // A file knows more than its picture alone, such as its name and what the camera wrote down.
        let files = if forms.contains(&Form::Files) { files(&clipboard.read(Form::Files)?) } else { Vec::new() };
        if files.iter().any(|file| Kind::of(file).ok().flatten().is_some_and(media::is_picture)) {
            return Ok(Self::Files(files));
        }
        match Self::picture(clipboard, &forms) {
            Err(Error::NotCopied(_)) if !files.is_empty() => Ok(Self::Files(files)),
            picture => picture,
        }
    }

    /// A program knows best what its text is without its looks. Only when it does not say, that is worked out here.
    fn text(clipboard: &impl Clipboard, forms: &[Form]) -> Option<Self> {
        let read = |form| if forms.contains(&form) { clipboard.read(form).ok() } else { None };
        let words = || read(Form::Text).map(|bytes| words(&bytes)).filter(|words| !words.is_empty()).map(Self::Words);
        let page = || read(Form::Page).map(|bytes| Self::Styled(Kind::Html, page::part_of(&bytes)));
        let rich = || read(Form::Rich).map(|bytes| Self::Styled(Kind::Rtf, bytes));
        words().or_else(page).or_else(rich)
    }

    /// The best form that is whole.
    fn picture(clipboard: &impl Clipboard, forms: &[Form]) -> Result<Self> {
        let rank = |form| match form {
            Form::Png => Some(0),
            // Of these the first is the one that the program made itself.
            Form::Dib | Form::DibV5 => Some(1),
            // It shows the picture only nearly as it is.
            Form::Jpeg => Some(2),
            _ => None,
        };
        let mut ranked: Vec<_> = forms.iter().filter_map(|&form| Some((rank(form)?, form))).collect();
        ranked.sort_by_key(|&(rank, _)| rank);
        let mut failed = Error::NotCopied("picture");
        for (_, form) in ranked {
            let made = clipboard.read(form).map_err(Error::from).and_then(|bytes| match form {
                Form::Png => whole_png(bytes),
                Form::Jpeg => Ok(bytes),
                _ => dib::as_file(&bytes),
            });
            match made {
                Ok(bytes) => return Ok(Self::Picture(bytes)),
                Err(error) => failed = error,
            }
        }
        Err(failed)
    }

    /// Each file that comes of it, by the name of what it is made of.
    pub fn sources(&self, names: Names) -> Vec<PathBuf> {
        match self {
            Self::Files(files) => files.clone(),
            Self::Picture(_) => vec![names.picture.into()],
            Self::Words(_) | Self::Styled(..) => vec![names.text.into()],
        }
    }

    /// Makes the file of the source at `place`. What is in the folder already keeps its name, and the new file gets a number.
    pub fn paste(&self, place: usize, to: Kind, folder: &Path, names: Names, progress: Progress) -> Result<Report> {
        let source = self.sources(names).swap_remove(place);
        let name = if matches!(self, Self::Files(_)) { stem(&source) } else { source.to_string_lossy().into_owned() };
        let change = |file: &Path, name: &str| {
            let goal = Goal { kind: Some(to), ..Goal::default() };
            convert(&Job { input: file.to_owned(), name: name.to_owned() }, folder, false, &goal, progress)
        };
        let write = |name: &str| {
            let output = folder.join(format!("{name}.{}", to.endings()[0]));
            match self {
                Self::Files(_) if Kind::of(&source)? != Some(to) => change(&source, name),
                Self::Files(_) => put(&output, |part| copy(&source, part)),
                Self::Picture(bytes) => change(&held(&folder.join(name), bytes)?.0, name),
                Self::Words(words) => put(&output, |part| Ok(fs::write(part, words).map(|()| Vec::new())?)),
                Self::Styled(from, bytes) => {
                    let source = held(&folder.join(name), bytes)?;
                    put(&output, |part| {
                        Writing::open(&source.0, *from, to, &|_| ControlFlow::Continue(()))?.write_first(part, name)
                    })
                }
            }
        };
        guarded(|| with_free_name(folder, &name, to, write))
    }
}

/// Another program may take a name between the look at the folder and the end of the work.
fn with_free_name(folder: &Path, name: &str, to: Kind, write: impl Fn(&str) -> Result<Report>) -> Result<Report> {
    let is_free = |name: &String| {
        let file = format!("{name}.{}", to.endings()[0]);
        // Several pages become a folder of the bare name.
        !folder.join(file).exists() && !folder.join(name).exists()
    };
    let numbered = (2_u32..).map(|number| format!("{name} ({number})"));
    for name in std::iter::once(name.to_owned()).chain(numbered).filter(is_free) {
        match write(&name) {
            Err(Error::OutputExists(_)) => {}
            done => return done,
        }
    }
    Err(Error::OutputExists(name.to_owned()))
}

/// The bytes as a file that goes away again.
fn held(beside: &Path, bytes: &[u8]) -> Result<Part> {
    let part = Part::of(beside)?;
    fs::write(&part.0, bytes)?;
    Ok(part)
}

fn copy(from: &Path, to: &Path) -> Result<Vec<String>> {
    // Not `fs::copy`, which wants the output for itself alone.
    io::copy(&mut File::open(from)?, &mut File::create(to)?)?;
    Ok(Vec::new())
}

fn put(output: &Path, write: impl FnOnce(&Path) -> Result<Vec<String>>) -> Result<Report> {
    let part = Part::of(output)?;
    let losses = write(&part.0)?.into_iter().map(|what| Loss { layer: String::new(), what }).collect();
    let bytes = part.length()?;
    part.finish(output, false)?;
    Ok(Report { output: output.to_owned(), bytes_before: bytes, bytes_after: bytes, recovery: None, layers: 0, losses })
}

/// The letters before the zero at the end.
fn words(bytes: &[u8]) -> String {
    let units = bytes.as_chunks().0.iter().map(|&pair| u16::from_le_bytes(pair)).take_while(|&unit| unit != 0);
    char::decode_utf16(units).map(|sign| sign.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

/// The PNG alone: its place on the clipboard can be larger. A cut one is refused.
fn whole_png(mut bytes: Vec<u8>) -> Result<Vec<u8>> {
    const SIGN: &[u8] = b"\x89PNG\r\n\x1A\n";
    /// Of a part without what is in it: how long it is, its name, and its sum.
    const AROUND: usize = 12;
    let part = |at: usize| {
        let length = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize;
        let (part, sum) = bytes.get(at + 4..at + AROUND + length)?.split_last_chunk::<4>()?;
        let mut counted = flate2::Crc::new();
        counted.update(part);
        (counted.sum() == u32::from_be_bytes(*sum)).then_some((at + AROUND + length, part.starts_with(b"IEND")))
    };
    let mut next = bytes.starts_with(SIGN).then_some((SIGN.len(), false));
    while let Some((at, false)) = next {
        next = part(at);
    }
    let (end, _) = next.ok_or_else(|| Error::Damaged("the copied PNG ends too early".into()))?;
    bytes.truncate(end);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;

    use super::*;
    use clipboard::Held;

    const NAMES: Names = Names { picture: "Picture", text: "Text" };

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("converter-pasted-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> =
                fs::read_dir(&self.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn list(files: &[&Path]) -> Vec<u8> {
        let names: String = files.iter().map(|file| format!("{}\0", file.display())).collect();
        [&20_u32.to_le_bytes()[..], &[0; 12], &1_u32.to_le_bytes(), &wide(&names), &[0, 0]].concat()
    }

    fn png(ends: bool) -> Vec<u8> {
        let part = |name: &[u8], body: &[u8]| {
            let mut sum = flate2::Crc::new();
            sum.update(name);
            sum.update(body);
            [&(body.len() as u32).to_be_bytes()[..], name, body, &sum.sum().to_be_bytes()].concat()
        };
        let head = part(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]);
        // One black dot, not packed.
        let dots = part(b"IDAT", &[0x78, 1, 1, 2, 0, 0xFD, 0xFF, 0, 0, 0, 2, 0, 1]);
        [b"\x89PNG\r\n\x1A\n".to_vec(), head, dots, if ends { part(b"IEND", b"") } else { Vec::new() }].concat()
    }

    /// One red dot.
    fn dib() -> Vec<u8> {
        let mut dib = [40_u32, 1, 1, 24 << 16 | 1].map(u32::to_le_bytes).concat();
        dib.resize(40, 0);
        dib.extend([0, 0, 255, 0]);
        dib
    }

    fn paste(copied: &Copied, to: Kind, folder: &Folder) -> Result<Report> {
        copied.paste(0, to, &folder.0, NAMES, &|_| ControlFlow::Continue(()))
    }

    #[test]
    fn a_text_is_taken_letter_by_letter() {
        let folder = Folder::new("text");
        let text = "Işık, İğne\r\n\tşöyle  \n照片 👩‍👩‍👧 é e\u{301}\r\n";
        let held = Held(vec![(Form::Page, b"<b>other</b>".to_vec()), (Form::Text, [wide(text), wide("\0garbage")].concat())]);
        let copied = Copied::take(&held, Kind::Txt).unwrap();
        let report = paste(&copied, Kind::Txt, &folder).unwrap();
        assert_eq!(fs::read(&report.output).unwrap(), text.as_bytes());
        paste(&copied, Kind::Txt, &folder).unwrap();
        fs::write(folder.0.join("Text (3).txt"), "of somebody").unwrap();
        paste(&copied, Kind::Txt, &folder).unwrap();
        assert_eq!(folder.names(), ["Text (2).txt", "Text (3).txt", "Text (4).txt", "Text.txt"]);
        assert_eq!(fs::read_to_string(folder.0.join("Text (3).txt")).unwrap(), "of somebody");
        assert_eq!(words(&[0x3C, 0xD8, b'a', 0]), "\u{FFFD}a");
    }

    #[test]
    fn a_text_with_looks_becomes_plain() {
        let folder = Folder::new("styled");
        let page = b"Version:0.9\r\n<html><meta charset=windows-1254><body>not this<!--StartFragment--><p>I\xC5\x9F\xC4\xB1k <b>ve</b> &amp;</p><p>two</p><!--EndFragment--> nor this</body></html>\0";
        let copied = Copied::take(&Held(vec![(Form::Rich, b"{".to_vec()), (Form::Page, page.to_vec())]), Kind::Txt).unwrap();
        let report = paste(&copied, Kind::Txt, &folder).unwrap();
        assert_eq!(fs::read_to_string(report.output).unwrap(), "Işık ve &\r\n\r\ntwo\r\n");
        let rich = br"{\rtf1\ansi\ansicpg1254 {\b a\'fe\u305?k}\par two}";
        let copied = Copied::take(&Held(vec![(Form::Rich, [&rich[..], b"\0\0\0"].concat())]), Kind::Txt).unwrap();
        let report = paste(&copied, Kind::Txt, &folder).unwrap();
        assert_eq!(fs::read_to_string(report.output).unwrap(), "aşık\r\n\r\ntwo\r\n");
        assert_eq!(folder.names(), ["Text (2).txt", "Text.txt"], "nothing else is left");
    }

    #[test]
    fn the_best_picture_that_is_whole_is_taken() {
        let take = |forms: Vec<(Form, Vec<u8>)>| Copied::take(&Held(forms), Kind::Png).unwrap();
        let of_dots = Copied::Picture(dib::as_file(&dib()).unwrap());
        let spare = [png(true), vec![0; 5]].concat();
        assert_eq!(take(vec![(Form::Jpeg, vec![1]), (Form::Dib, dib()), (Form::Png, spare)]), Copied::Picture(png(true)));
        assert_eq!(take(vec![(Form::Jpeg, vec![1]), (Form::Dib, dib()), (Form::Png, png(false))]), of_dots);
        assert_eq!(take(vec![(Form::Jpeg, vec![1]), (Form::DibV5, vec![0; 9]), (Form::Dib, dib())]), of_dots);
        assert_eq!(take(vec![(Form::Dib, vec![2]), (Form::Jpeg, vec![1])]), Copied::Picture(vec![1]));
        for cut in 0..png(true).len() {
            assert!(whole_png(png(true)[..cut].to_vec()).is_err());
        }
    }

    #[test]
    fn a_png_comes_as_it_is() {
        let folder = Folder::new("png");
        let copied = Copied::take(&Held(vec![(Form::Png, png(true))]), Kind::Png).unwrap();
        let report = paste(&copied, Kind::Png, &folder).unwrap();
        assert_eq!(fs::read(report.output).unwrap(), png(true));
        assert_eq!(folder.names(), ["Picture.png"]);
    }

    #[test]
    fn copied_files_keep_their_names() {
        let (from, folder) = (Folder::new("from"), Folder::new("files"));
        let [photo, note] = ["İğne 1.png", "note.txt"].map(|name| from.0.join(name));
        fs::write(&photo, png(true)).unwrap();
        fs::write(&note, "words").unwrap();
        let copied = Copied::take(&Held(vec![(Form::Dib, dib()), (Form::Files, list(&[&photo, &note]))]), Kind::Png).unwrap();
        assert_eq!(copied, Copied::Files(vec![photo.clone(), note.clone()]));
        let report = paste(&copied, Kind::Png, &folder).unwrap();
        assert_eq!(fs::read(report.output).unwrap(), png(true));
        paste(&copied, Kind::Png, &folder).unwrap();
        assert_eq!(folder.names(), ["İğne 1 (2).png", "İğne 1.png"]);
        let refused = copied.paste(1, Kind::Mp4, &folder.0, NAMES, &|_| ControlFlow::Continue(()));
        assert!(matches!(refused, Err(Error::CannotBecome { .. })), "{refused:?}");

        let gone = list(&[Path::new("D:/none/gone.png")]);
        let with_dots = Copied::take(&Held(vec![(Form::Files, gone.clone()), (Form::Dib, dib())]), Kind::Png).unwrap();
        assert!(matches!(with_dots, Copied::Picture(_)));
        assert!(matches!(Copied::take(&Held(vec![(Form::Files, gone)]), Kind::Png).unwrap(), Copied::Files(_)));
    }

    #[test]
    fn what_is_not_there_is_told() {
        let of_text = Held(vec![(Form::Text, wide("a"))]);
        assert!(matches!(Copied::take(&of_text, Kind::Jpeg), Err(Error::NotCopied("picture"))));
        assert!(matches!(Copied::take(&Held(vec![(Form::Dib, dib())]), Kind::Txt), Err(Error::NotCopied("text"))));
        assert!(matches!(Copied::take(&Held(vec![(Form::Text, wide("\0"))]), Kind::Txt), Err(Error::NotCopied("text"))));
        assert!(matches!(Copied::take(&Held(vec![(Form::Dib, vec![1])]), Kind::Png), Err(Error::Damaged(_))));
    }
}
