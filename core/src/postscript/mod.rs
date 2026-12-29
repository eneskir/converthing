//! Runs a PostScript drawing, as a printer does, and writes what it draws as a PDF, with text as text and colours as they are.

mod bands;
mod font;
mod machine;
mod page;
mod paint;
mod program;
mod value;

use std::collections::BTreeMap;
use std::thread;

use crate::document::{Loss, times};
use crate::error::{Error, Result};
use crate::pdf::file::find;
use machine::{Halt, Machine};
use paint::Sheet;
use value::Stream;

const HEAD_FOR_DOS: [u8; 4] = [0xC5, 0xD0, 0xD3, 0xC6];
/// Paper for those that do not say how large a page is.
const PAPER: [f64; 4] = [0.0, 0.0, 595.0, 842.0];

/// The PostScript without the preview that a file for DOS has around it.
fn words_of(file: &[u8]) -> &[u8] {
    if !file.starts_with(&HEAD_FOR_DOS) {
        return file;
    }
    let number = |at: usize| file.get(at..at + 4)?.try_into().ok().map(|bytes| u32::from_le_bytes(bytes) as usize);
    let part = || {
        let (start, length) = (number(4)?, number(8)?);
        let rest = file.get(start..)?;
        rest.get(..length).or(Some(rest))
    };
    part().unwrap_or_default()
}

/// The four numbers behind a remark. They may stand at the end of the file, with a word here that says so.
fn sides(words: &[u8], remark: &[u8]) -> Option<[f64; 4]> {
    let mut at = 0;
    while let Some(found) = find(&words[at..], remark) {
        at += found + remark.len();
        let line = words[at..].split(|byte| matches!(byte, b'\n' | b'\r')).next()?;
        let text = String::from_utf8_lossy(line);
        let numbers: Vec<f64> = text.split_whitespace().map_while(|word| word.parse().ok()).collect();
        if let [left, bottom, right, top] = numbers[..]
            && numbers.iter().all(|side| side.abs() < 1e6)
            && right > left
            && top > bottom
        {
            return Some([left, bottom, right, top]);
        }
    }
    None
}

/// The page, and whether nothing in the program can change it.
fn area(words: &[u8]) -> ([f64; 4], bool) {
    let first = words.split(|byte| matches!(byte, b'\n' | b'\r')).next().unwrap_or_default();
    let area = sides(words, b"%%HiResBoundingBox:")
        .or_else(|| sides(words, b"%%ExactBoundingBox:"))
        .or_else(|| sides(words, b"%%BoundingBox:"));
    let paper = || {
        let line = &words[find(words, b"%%DocumentMedia:")? + 16..];
        let line = String::from_utf8_lossy(line.split(|byte| matches!(byte, b'\n' | b'\r')).next()?).into_owned();
        let numbers: Vec<f64> = line.split_whitespace().skip(1).map_while(|word| word.parse().ok()).collect();
        let [wide, high, ..] = numbers[..] else { return None };
        (wide > 0.0 && high > 0.0).then_some([0.0, 0.0, wide, high])
    };
    if find(first, b"EPSF").is_some() {
        return (area.unwrap_or(PAPER), area.is_some());
    }
    (paper().unwrap_or(PAPER), false)
}

/// The drawing as a PDF, and what is missing or different there.
pub fn as_pdf(file: &[u8]) -> Result<(Vec<u8>, Vec<Loss>)> {
    /// Programs within programs stand on the stack; only memory that is used counts.
    const STACK: usize = 1 << 28;
    thread::scope(|scope| {
        let runner = thread::Builder::new().stack_size(STACK).spawn_scoped(scope, || run(words_of(file)))?;
        runner.join().unwrap_or(Err(Error::OnlyForPrint))
    })
}

fn run(words: &[u8]) -> Result<(Vec<u8>, Vec<Loss>)> {
    let (area, is_fixed) = area(words);
    let mut machine = Machine::new(Sheet::new(area, is_fixed));
    machine.prepare_fonts();
    let done = machine.run_file(&Stream::new(words.to_vec()));
    let mut losses = Vec::new();
    match done {
        _ if !machine.sheet.has_drawn() && !machine.sheet.has_pages() => return Err(Error::OnlyForPrint),
        Ok(()) | Err(Halt::Quit | Halt::Stop | Halt::Exit) => {}
        Err(_) => {
            losses.push(Loss { layer: String::new(), what: "the end of the drawing is missing: its data breaks off".to_owned() });
        }
    }
    // Drawings for other documents do not always say that their page is over.
    if machine.sheet.has_drawn() {
        machine.sheet.end_page().map_err(|_| Error::OnlyForPrint)?;
    }
    machine.finish_fonts().map_err(|_| Error::OnlyForPrint)?;
    let sheet = std::mem::replace(&mut machine.sheet, Sheet::new(PAPER, false));
    let missing: BTreeMap<_, _> = sheet.losses.clone();
    losses.extend(missing.into_iter().map(|(what, count)| Loss { layer: String::new(), what: times(what, count) }));
    Ok((sheet.finish()?, losses))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(program: &str) -> String {
        let (file, losses) = as_pdf(program.as_bytes()).unwrap();
        assert!(losses.is_empty());
        crate::pdf::words_of(file, 0)
    }

    #[test]
    fn a_page_holds_what_the_program_draws() {
        let words = drawn(
            "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 50 40\n/x 10 def 2 2 scale 0 .5 1 setrgbcolor x x moveto 5 0 rlineto 0 5 rlineto closepath fill\n",
        );
        assert_eq!(words.replace("\n\n", "\n"), "0 0.5 1 rg\n20 20 m\n30 20 l\n30 30 l\nh\nf\n");
    }

    #[test]
    fn loops_and_faults_do_not_run_for_ever() {
        assert!(as_pdf(b"%!PS\n{} loop").is_err());
        assert!(as_pdf(b"%!PS\n/f {f f} def f").is_err());
        assert!(as_pdf(b"%!PS\n2000000000 string").is_err());
        assert!(as_pdf(b"%!PS\nno-such-word").is_err());
        assert!(as_pdf(b"%!PS a drawing without any").is_err());
    }

    #[test]
    fn what_was_drawn_before_a_fault_stays() {
        let (_, losses) = as_pdf(b"%!PS\n0 0 9 9 rectfill no-such-word").unwrap();
        assert_eq!(losses.len(), 1);
    }

    #[test]
    fn the_box_is_found_at_the_end_too() {
        let words = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: (atend)\n%%Trailer\n%%BoundingBox: 1 2 30 40\n";
        assert_eq!(area(words), ([1.0, 2.0, 30.0, 40.0], true));
    }
}
