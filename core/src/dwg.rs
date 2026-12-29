//! Drawings of AutoCAD (DWG), turned into the DXF that says the same, and back. LibreDWG does both, programs that stand in the
//! folder `drawings` beside this one. They run for themselves, so a broken drawing can end them and nothing else.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::document::Loss;
use crate::dxf;
use crate::error::{Error, Result};
use crate::place::Part;

const READER: &str = "dwg2dxf.exe";
const WRITER: &str = "dxf2dwg.exe";
/// The version that every program of the last 25 years opens, and that LibreDWG writes best.
const VERSION: &str = "r2000";
const MISSING: &str = "the part for drawings of AutoCAD";
const DAMAGED: &str = "the drawing is damaged, so parts of it may be missing";
const OLD: &str = "the drawing is from before 1988, so symbols in it may lie a little aside";
const OTHERS: &str = "objects of an unknown kind left out";

/// Every version names itself in its first six signs, as `AC1032`, and the oldest ones as `AC2.10`.
pub fn is_one(head: &[u8]) -> bool {
    let Some([b'A', b'C', b'1' | b'2', second, rest @ ..]) = head.first_chunk::<7>() else { return false };
    let is_digit = |sign: &u8| sign.is_ascii_digit();
    (*second == b'0' || *second == b'.') && rest[..2].iter().all(is_digit) && rest[2] == 0
}

fn room() -> PathBuf {
    let beside = || Some(std::env::current_exe().ok()?.parent()?.join("drawings"));
    std::env::var_os("CONVERTHING_DRAWINGS").map(PathBuf::from).or_else(beside).unwrap_or_default()
}

/// Writes the DXF and says what is missing in it.
pub fn to_dxf(input: &Path, output: &Path) -> Result<Vec<Loss>> {
    let (text, losses) = as_dxf(&fs::read(input)?)?;
    fs::write(output, text)?;
    Ok(losses.into_iter().map(|what| Loss { layer: String::new(), what }).collect())
}

fn scratch() -> Result<Part> {
    Part::folder(&std::env::temp_dir().join(format!("converthing-drawing-{}", std::process::id())))
}

/// Writes the DWG of a DXF and says what is missing in it.
pub fn from_dxf(input: &Path, output: &Path) -> Result<Vec<Loss>> {
    let (drawing, losses) = as_dwg(&fs::read(input)?)?;
    fs::write(output, drawing)?;
    Ok(losses.into_iter().map(|what| Loss { layer: String::new(), what }).collect())
}

/// The bytes of a DWG for those of a DXF, and what is missing in it. It is read again, as the writer does not say all.
pub fn as_dwg(dxf: &[u8]) -> Result<(Vec<u8>, Vec<String>)> {
    let folder = scratch()?;
    let file = folder.0.join("made.dwg");
    fs::write(folder.0.join("made.dxf"), dxf)?;
    run(&folder.0, WRITER, &["--as", VERSION, "-o", "made.dwg", "made.dxf"])?;
    let drawing = fs::read(file).unwrap_or_default();
    if !is_one(&drawing) {
        return Err(Error::Broken);
    }
    let (again, _) = as_dxf(&drawing)?;
    let (before, after) = (dxf::counted(dxf)?, dxf::counted(&again)?);
    let is_whole = before.iter().all(|(kind, count)| after.get(kind).is_some_and(|there| there >= count));
    Ok((drawing, if is_whole { Vec::new() } else { vec![OTHERS.to_owned()] }))
}

/// The bytes of the DXF, and what is missing in it.
pub fn as_dxf(bytes: &[u8]) -> Result<(Vec<u8>, Vec<String>)> {
    let folder = scratch()?;
    fs::write(folder.0.join("drawing.dwg"), bytes)?;
    let (is_fine, said) = run(&folder.0, READER, &["-o", "drawing.dxf", "drawing.dwg"])?;
    let text = fs::read(folder.0.join("drawing.dxf")).unwrap_or_default();
    if text.is_empty() {
        return Err(Error::Broken);
    }
    let mut losses = Vec::new();
    if !is_fine {
        losses.push(DAMAGED.to_owned());
    }
    // Their blocks begin at a point that LibreDWG cannot find there.
    let is_old = !bytes.starts_with(b"AC10") || bytes < b"AC1006".as_slice();
    if is_old && dxf::counted(&text)?.contains_key("INSERT") {
        losses.push(OLD.to_owned());
    }
    if unwritten(&said, &text) {
        losses.push(OTHERS.to_owned());
    }
    Ok((counted(&text), losses))
}

/// Drawings older than release 13 name the blocks of their dimensions only `*D`, and each dimension counts them: `*D1`.
fn counted(text: &[u8]) -> Vec<u8> {
    const MARK: &[u8] = b"*D";
    let mut out = Vec::with_capacity(text.len() + 64);
    let mut lines = text.split_inclusive(|byte| *byte == b'\n');
    let (mut is_block, mut count) = (false, 0);
    while let Some(code) = lines.next() {
        let value = lines.next().unwrap_or_default();
        out.extend_from_slice(code);
        match code.trim_ascii() {
            b"0" => is_block = value.trim_ascii() == b"BLOCK",
            b"2" if is_block && value.trim_ascii() == MARK => {
                count += 1;
                out.extend_from_slice(MARK);
                out.extend_from_slice(count.to_string().as_bytes());
                out.extend_from_slice(&value[value.trim_ascii_end().len()..]);
                continue;
            }
            _ => {}
        }
        out.extend_from_slice(value);
    }
    out
}

/// Lets a program work in a folder. It gets bare names, as it knows only the letters of the language of Windows. Whether it is
/// content, and what it said.
fn run(folder: &Path, program: &str, orders: &[&str]) -> Result<(bool, String)> {
    const HIDDEN_AND_BEHIND: u32 = 0x0800_0000 | 0x0000_4000;
    const PAUSE: Duration = Duration::from_millis(10);
    /// A drawing of 200 MB takes less than half of it.
    const LONGEST: Duration = Duration::from_mins(5);
    const MOST_SAID: u64 = 1 << 24;
    let program = room().join(program);
    if !program.is_file() {
        return Err(Error::MissingPart(MISSING));
    }
    let mut command = Command::new(program);
    command.args(["-y", "-v1"]).args(orders).current_dir(folder).creation_flags(HIDDEN_AND_BEHIND);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    tether::tie(&child)?;
    let pipe = child.stderr.take();
    thread::scope(|scope| {
        let said = scope.spawn(|| {
            let mut said = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.by_ref().take(MOST_SAID).read_to_end(&mut said);
                // It waits for whoever does not listen.
                let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            }
            String::from_utf8_lossy(&said).into_owned()
        });
        let begin = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if begin.elapsed() > LONGEST {
                child.kill()?;
                child.wait()?;
                return Err(Error::Broken);
            }
            thread::sleep(PAUSE);
        };
        Ok((status.success(), said.join().unwrap_or_default()))
    })
}

/// Whether it knew shapes that it did not write. It names them as in `Unstable Class entity 517 HELIX (0xfff)`.
fn unwritten(said: &str, text: &[u8]) -> bool {
    let names: BTreeSet<&str> =
        said.lines().filter_map(|line| line.split_once(" Class entity ")?.1.split_whitespace().nth(1)).collect();
    if names.is_empty() {
        return false;
    }
    let text = String::from_utf8_lossy(text);
    let mut lines = text.lines();
    let mut written = BTreeSet::new();
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
        if code.trim() == "0" {
            written.insert(value.trim());
        }
    }
    !names.is_subset(&written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawing_names_its_version() {
        assert!(is_one(b"AC1032\0\0"));
        assert!(is_one(b"AC1015\0\0"));
        assert!(is_one(b"AC1.40\0\0"));
        assert!(is_one(b"AC2.10\0\0"));
        assert!(!is_one(b"AC1032"));
        assert!(!is_one(b"AC1032 is a version"));
        assert!(!is_one(b"ACCOUNT\0"));
    }

    #[test]
    fn dimensions_find_their_blocks() {
        let text = b"  0\r\nBLOCK\r\n  2\r\n*D\r\n  0\r\nTEXT\r\n  2\r\n*D\r\n  0\r\nBLOCK\r\n  2\r\n*D\r\n  2\r\nX\r\n  0";
        let made = b"  0\r\nBLOCK\r\n  2\r\n*D1\r\n  0\r\nTEXT\r\n  2\r\n*D\r\n  0\r\nBLOCK\r\n  2\r\n*D2\r\n  2\r\nX\r\n  0";
        assert_eq!(counted(text), made);
    }

    #[test]
    fn shapes_that_are_not_written_are_missed() {
        let said = "Warning: Unstable Class entity 517 HELIX (0xfff) 138/1BF\nWarning: Unstable Class object 520 SECTION (0x4)";
        assert!(unwritten(said, b"  0\nLINE\n  8\n0\n  1\nHELIX\n"));
        assert!(!unwritten(said, b"  0\nHELIX\n  8\n0\n"));
        assert!(!unwritten("Warning: Unknown flag", b"  0\nLINE\n"));
    }
}
