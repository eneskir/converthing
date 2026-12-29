use std::{io, thread};

use crate::bytes;
use crate::kind::Kind;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("the file is damaged: {0}")]
    Damaged(String),
    #[error("the memory of this computer did not suffice")]
    NoMemory,
    #[error("not supported yet: {0}")]
    Unsupported(String),
    #[error("the PDF is protected")]
    Locked,
    #[error("the owner of the PDF does not allow copying from it")]
    Restricted,
    #[error("the RAR is damaged, or packed in a way that Windows does not unpack rightly: {0}")]
    UnsureRar(String),
    #[error("the archive opens only with a password")]
    LockedArchive,
    #[error("the password does not open this archive")]
    WrongPassword,
    #[error("a part of this archive is missing: {0}")]
    MissingArchivePart(String),
    #[error("the document opens only with a password")]
    LockedDocument,
    #[error("only {0} can read this document, and it is not on this computer")]
    NoOffice(&'static str),
    #[error("Office did not convert the document: {0}")]
    NotByOffice(String),
    #[error("the PDF is signed, and any change would break the signature")]
    Signed,
    #[error("the text of this PDF can be found and copied already")]
    Searchable,
    /// Illustrator can keep a drawing for itself alone.
    #[error("the drawing is not in the file: in Illustrator, save it with Create PDF Compatible File")]
    NoDrawing,
    /// It can also keep it in its own words, and CorelDRAW writes files that hold nothing else.
    #[error(
        "the pages are empty, and only Illustrator can read the drawing behind them: save it there with Create PDF Compatible File"
    )]
    OnlyIllustrator,
    /// PostScript is a program for printers. The words hold for one that is damaged, never ends or draws nothing.
    #[error("the drawing in this PostScript file could not be read")]
    OnlyForPrint,
    /// Photoshop can keep the layers alone.
    #[error("the finished picture is not in the file: in Photoshop, save it with Maximize Compatibility")]
    NoFinishedPicture,
    #[error("the converter broke off; please report this file")]
    Broken,
    #[error("{0} already exists")]
    OutputExists(String),
    #[error("what this file is could not be told")]
    Unknown,
    #[error("this {from} cannot become {to}")]
    CannotBecome { from: Kind, to: Kind },
    #[error("a moment of a video becomes a picture, and {0} is none")]
    NoStill(Kind),
    #[error("a part can be taken out of a sound or a video, and not as {0}")]
    NoPart(Kind),
    #[error("it gives the original back only together with {0}, which is not beside it")]
    NoPartner(String),
    #[error("it lasts only {0}")]
    NotSoLong(String),
    #[error("a video is made of pictures, and {0} is none")]
    NoSlide(Kind),
    #[error("pictures become a video (MP4, MOV, MKV, WebM, AVI) or a moving picture (GIF, WebP, PNG, AVIF)")]
    NoShow,
    #[error("a video goes on moving as a GIF, WebP, PNG or AVIF, not as {0}")]
    StandsStill(Kind),
    #[error("say what this {0} should become")]
    Undecided(Kind),
    #[error("nothing can be made of this {0} yet")]
    NoOffer(Kind),
    #[error("this {from} cannot be fitted to a size{}", .to.map_or(String::new(), |to| format!(" as {to}")))]
    CannotFit { from: Kind, to: Option<Kind> },
    #[error("a form takes a photo as JPG or PNG, and this {0} cannot become what it asks for")]
    NotForAForm(Kind),
    #[error("the form asks for more than could be kept: {0}")]
    FormUnmet(String),
    #[error("it cannot get that small, it needs about {}", bytes::told(bytes::enough(*.0)))]
    TooSmall(u64),
    #[error("there is no {0} in this file")]
    Lacks(&'static str),
    #[error("there is no {0} on the clipboard")]
    NotCopied(&'static str),
    #[error("there is no layer named {0} in this file")]
    NoLayer(String),
    #[error("the outlines of this font are those of a {0}, so choose that")]
    OtherOutlines(Kind),
    #[error("what this {0} tells about itself cannot be taken out of it")]
    CannotClean(Kind),
    #[error("the editing data of another program inside it may hold the same: take them out as well (--remove editing)")]
    EditingStays,
    #[error("it could not be made sure that nothing of what should go is left")]
    NotClean,
    #[error("nothing is left without these layers")]
    NothingLeft,
    #[error("{0} is missing: it belongs beside the converter")]
    MissingPart(&'static str),
    #[error("Windows has no text reader here: adding a language to Windows brings one")]
    NoReader,
    #[error("Windows has no voice for {0} here: adding speech to that language in Windows brings one")]
    NoVoice(String),
    #[error("Windows has no such voice, only: {0}")]
    OtherVoices(String),
    #[error("stopped")]
    Stopped,
}

/// A fault in one file must not end the work on others.
pub fn guarded<T: Send>(work: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    /// Objects nest; the usual megabyte is little for that.
    const STACK: usize = 1 << 26;
    thread::scope(|scope| {
        let worker = thread::Builder::new().stack_size(STACK).spawn_scoped(scope, work)?;
        worker.join().unwrap_or(Err(Error::Broken))
    })
}

pub fn damaged<T>(what: impl Into<String>) -> Result<T> {
    Err(Error::Damaged(what.into()))
}
