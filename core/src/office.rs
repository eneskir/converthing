//! Documents of Word, Excel and PowerPoint. The programs themselves write them, so that a page looks as it does there. Where one
//! is missing or does not manage it, LibreOffice does (`suite.rs`).

use std::path::Path;
use std::sync::OnceLock;

use clerk::{Done, Fault, Lost, Program, To};

use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::media::Progress;
use crate::place::Part;
use crate::{outside, suite, tables};

fn program(from: Kind) -> Option<Program> {
    match from {
        Kind::Docx | Kind::Doc | Kind::Odt | Kind::Rtf => Some(Program::Word),
        Kind::Xlsx | Kind::Xls | Kind::Ods => Some(Program::Excel),
        Kind::Pptx | Kind::Ppt | Kind::Odp => Some(Program::PowerPoint),
        _ => None,
    }
}

/// The program that writes a document of this kind, where this computer does not have it.
pub fn lacking(from: Kind) -> Option<&'static str> {
    static THERE: OnceLock<[bool; 3]> = OnceLock::new();
    let [word, excel, power_point] =
        *THERE.get_or_init(|| [Program::Word, Program::Excel, Program::PowerPoint].map(Program::is_there));
    let (name, is_there) = match program(from)? {
        Program::Word => ("Word", word),
        Program::Excel => ("Excel", excel),
        Program::PowerPoint => ("PowerPoint", power_point),
    };
    (!is_there && !suite::is_here()).then_some(name)
}

pub fn is_document(from: Kind) -> bool {
    program(from).is_some()
}

fn wanted(from: Kind, to: Kind) -> Option<(Program, To)> {
    let program = program(from).filter(|_| from != to)?;
    let to = match (program, to) {
        (_, Kind::Pdf) => To::Pdf,
        (Program::Word, Kind::Docx) | (Program::Excel, Kind::Xlsx) | (Program::PowerPoint, Kind::Pptx) => To::Usual,
        (Program::Word, Kind::Odt) | (Program::Excel, Kind::Ods) | (Program::PowerPoint, Kind::Odp) => To::Open,
        _ => return None,
    };
    Some((program, to))
}

pub fn can(from: Kind, to: Kind) -> bool {
    wanted(from, to).is_some()
}

/// The programs do not tell how far they are.
pub fn write(input: &Path, from: Kind, to: Kind, output: &Path, progress: Progress) -> Result<Vec<String>> {
    if suite::is_first() {
        return suite::write(input, from, to, output, progress);
    }
    // Microsoft's programs ask a server for what a document names there. LibreOffice does not.
    if suite::is_here() && outside::may_ask(input, from) {
        return suite::write(input, from, to, output, progress);
    }
    let near = Part::of(&std::env::temp_dir().join(format!("converthing-near-{}", std::process::id())))?;
    let changed = outside::without(input, from, &near.0)?;
    let document = if changed.is_some() { &near.0 } else { input };
    let mut done = by_microsoft(input, document, from, to, output, progress);
    if let (Ok(losses), Some(true)) = (&mut done, changed) {
        losses.push(suite::NAMED.to_owned());
    }
    match done {
        // One without a licence asks for it, and another may be broken.
        Err(first @ (Error::NoOffice(_) | Error::NotByOffice(_))) if suite::is_here() => {
            match suite::write(input, from, to, output, progress) {
                Err(Error::NotByOffice(_) | Error::Broken) if !matches!(first, Error::NoOffice(_)) => Err(first),
                done => done,
            }
        }
        done => done,
    }
}

/// `input` gives the name, and `document` is what they get to see.
fn by_microsoft(input: &Path, document: &Path, from: Kind, to: Kind, output: &Path, progress: Progress) -> Result<Vec<String>> {
    let (program, to) = wanted(from, to).ok_or(Error::Broken)?;
    // The ending decides how they read it, and it may be a wrong one.
    let name = if from.suits(input) { input.to_owned() } else { input.with_extension(from.endings()[0]) };
    let name = name.file_name().unwrap_or_default();
    match clerk::write(program, document, name, to, output, || progress(0.0).is_continue()) {
        Ok(Done { lost, sheets }) => {
            if to == To::Open && program == Program::Excel {
                tables::restore_names(output, &sheets)?;
            }
            Ok(lost.into_iter().map(told).map(str::to_owned).collect())
        }
        Err(Fault::Missing) => Err(Error::NoOffice(match program {
            Program::Word => "Word",
            Program::Excel => "Excel",
            Program::PowerPoint => "PowerPoint",
        })),
        Err(Fault::Locked) => Err(Error::LockedDocument),
        Err(Fault::Stopped) => Err(Error::Stopped),
        Err(Fault::Asked) => Err(Error::NotByOffice("it asked something".into())),
        Err(Fault::Stuck) => Err(Error::NotByOffice("it did not go on".into())),
        Err(Fault::Said(words)) => Err(Error::NotByOffice(words)),
        Err(Fault::Io(error)) => Err(error.into()),
    }
}

fn told(lost: Lost) -> &'static str {
    match lost {
        Lost::Comments => "the comments are not in it",
        Lost::Marks => "changes that were marked are in it as if accepted",
        Lost::Macros => "the macros are not in it",
        Lost::Notes => "the speaker notes are not in it",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_stay_with_their_program() {
        assert!(can(Kind::Doc, Kind::Docx) && can(Kind::Xls, Kind::Ods) && can(Kind::Odp, Kind::Pdf));
        assert!(!can(Kind::Docx, Kind::Docx) && !can(Kind::Docx, Kind::Xlsx) && !can(Kind::Csv, Kind::Pdf));
    }
}
