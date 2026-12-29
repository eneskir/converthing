//! Documents of Office on computers without Microsoft's. LibreOffice writes them, a program that stands in the folder `office`
//! beside this one, or that a person installed. It has a folder of its own for each document, so it shares nothing with one that
//! somebody works in, and nobody sees it.

use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::media::Progress;
use crate::outside;
use crate::parts::{self, Parts};
use crate::place::Part;
use crate::traces::{self, Trace};

const PROGRAM: &str = "program/soffice.bin";
const DOCUMENT: &str = "document";
const COMMENTS: &str = "the comments are not in it";
const MARKS: &str = "changes that were marked are in it as if accepted";
const NOTES: &str = "the speaker notes are not in it";
const MACROS: &str = "the macros are not in it";
pub const NAMED: &str = "pictures that the file names but that do not lie beside it are missing";

/// Macros do not run, and nothing is fetched from the internet. Pictures and letters stay as fine as they are. Aptos comes only
/// with Microsoft's Office: Calibri has lines of the same height, and its letters are nearly as wide.
const SETTINGS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="BlockUntrustedRefererLinks" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="DisableMacrosExecution" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Misc"><prop oor:name="FirstRun" oor:op="fuse"><value>false</value></prop></item>
"#;
/// As LibreOffice writes names of letters: small and without spaces.
const NEWER_LETTERS: [&str; 4] = ["aptos", "aptosdisplay", "aptosnarrow", "aptossemibold"];
const THEIR_STAND_INS: &str = "Calibri;Carlito";

fn room() -> Option<PathBuf> {
    let given = std::env::var_os("CONVERTHING_OFFICE").map(PathBuf::from);
    let beside = || Some(std::env::current_exe().ok()?.parent()?.join("office"));
    let installed = || Some(PathBuf::from(std::env::var_os("ProgramFiles")?).join("LibreOffice"));
    [given, beside(), installed()].into_iter().flatten().find(|room| room.join(PROGRAM).is_file())
}

pub fn is_here() -> bool {
    room().is_some()
}

/// Whether it comes before Microsoft's, so that it can be tried where both are.
pub fn is_first() -> bool {
    std::env::var_os("CONVERTHING_OFFICE_FIRST").is_some() && is_here()
}

/// Writes the document in another kind and says what is missing in it.
pub fn write(input: &Path, from: Kind, to: Kind, output: &Path, progress: Progress) -> Result<Vec<String>> {
    let room = room().ok_or(Error::MissingPart("the part for documents of Office"))?;
    let _turn = turn(progress)?;
    let folder = Part::folder(&std::env::temp_dir().join(format!("converthing-office-{}", std::process::id())))?;
    let profile = folder.0.join("profile");
    prepare(&room, &profile)?;
    let mut document = folder.0.join(DOCUMENT).with_extension(from.endings()[0]);
    fs::copy(input, &document)?;
    let shift = |document: &Path, to: Kind| -> Result<PathBuf> {
        let made = folder.0.join(if to == Kind::Pdf { "pdf" } else { "newer" });
        let result = made.join(DOCUMENT).with_extension(to.endings()[0]);
        run(&room, &profile, document, &made, to, progress)?;
        if result.is_file() { Ok(result) } else { Err(refused(input)) }
    };
    let mut losses = Vec::new();
    // Only the newer kinds can be looked into, and rid of what is marked in them.
    let newer = newer(from);
    if newer != from {
        document = shift(&document, newer)?;
    }
    if to == Kind::Pdf {
        let found = traces::of(&document)?;
        let has = |trace| found.iter().any(|found| found.trace == trace);
        if has(Trace::Changes) {
            traces::clean(&document, newer, &[Trace::Changes])?;
            losses.push(MARKS.to_owned());
        }
        losses.extend(has(Trace::Comments).then(|| COMMENTS.to_owned()));
        losses.extend(has(Trace::Notes).then(|| NOTES.to_owned()));
        losses.extend(outside::names_pictures(&document).then(|| NAMED.to_owned()));
    } else if has_macros(input) {
        losses.push(MACROS.to_owned());
    }
    if to != newer {
        document = shift(&document, to)?;
    }
    fs::copy(document, output)?;
    Ok(losses)
}

/// One at a time, as Microsoft's too: each takes some hundred megabytes.
fn turn(progress: Progress) -> Result<MutexGuard<'static, ()>> {
    static TURN: Mutex<()> = Mutex::new(());
    const PAUSE: Duration = Duration::from_millis(50);
    loop {
        match TURN.try_lock() {
            Ok(turn) => return Ok(turn),
            Err(TryLockError::Poisoned(turn)) => return Ok(PoisonError::into_inner(turn)),
            Err(TryLockError::WouldBlock) if progress(0.0).is_break() => return Err(Error::Stopped),
            Err(TryLockError::WouldBlock) => thread::sleep(PAUSE),
        }
    }
}

const fn newer(kind: Kind) -> Kind {
    match kind {
        Kind::Doc | Kind::Rtf => Kind::Docx,
        Kind::Xls => Kind::Xlsx,
        Kind::Ppt => Kind::Pptx,
        kind => kind,
    }
}

/// What it needs to know of itself. Where a finished one lies beside it, it starts in half the time.
fn prepare(room: &Path, profile: &Path) -> Result<()> {
    let user = profile.join("user");
    fs::create_dir_all(&user)?;
    copy_all(&room.join("profile"), profile)?;
    let mut text = SETTINGS.to_owned();
    for name in NEWER_LETTERS {
        // It is used only where the letters themselves are missing.
        let _ = writeln!(
            text,
            r#"<item oor:path="/org.openoffice.VCL/FontSubstitutions/org.openoffice.VCL:LocalizedFontSubstitutions['en']"><node oor:name="{name}" oor:op="replace"><prop oor:name="SubstFonts" oor:op="fuse"><value>{THEIR_STAND_INS}</value></prop></node></item>"#
        );
    }
    text.push_str("</oor:items>");
    fs::write(user.join("registrymodifications.xcu"), text)?;
    Ok(())
}

fn copy_all(from: &Path, to: &Path) -> Result<()> {
    let Ok(entries) = fs::read_dir(from) else { return Ok(()) };
    fs::create_dir_all(to)?;
    for entry in entries {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_all(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

/// Pictures keep all their dots, and a PDF tells screen readers what is what.
fn way(from: Kind, to: Kind) -> String {
    if to != Kind::Pdf {
        return to.endings()[0].to_owned();
    }
    let filter = match newer(from) {
        Kind::Xlsx | Kind::Ods => "calc_pdf_Export",
        Kind::Pptx | Kind::Odp => "impress_pdf_Export",
        _ => "writer_pdf_Export",
    };
    let is = |name: &str, kind: &str, value: &str| format!(r#""{name}":{{"type":"{kind}","value":"{value}"}}"#);
    let how = [
        is("ReduceImageResolution", "boolean", "false"),
        is("Quality", "long", "95"),
        is("UseTaggedPDF", "boolean", "true"),
        is("ExportBookmarks", "boolean", "true"),
        // A remark would lie on the page as a small picture, over the words.
        is("ExportNotes", "boolean", "false"),
    ];
    format!("pdf:{filter}:{{{}}}", how.join(","))
}

fn run(room: &Path, profile: &Path, document: &Path, folder: &Path, to: Kind, progress: Progress) -> Result<()> {
    const HIDDEN_AND_BEHIND: u32 = 0x0800_0000 | 0x0000_4000;
    const PAUSE: Duration = Duration::from_millis(30);
    const LONGEST: Duration = Duration::from_mins(15);
    /// It asks to be started again once it has settled in.
    const AGAIN: [i32; 2] = [79, 81];
    let from = document.extension().and_then(|ending| Kind::ending(ending.to_str()?)).ok_or(Error::Broken)?;
    let temp = profile.join("temp");
    fs::create_dir_all(&temp)?;
    let mut orders =
        vec!["--headless", "--invisible", "--norestore", "--nologo", "--nodefault", "--nolockcheck", "--nofirststartwizard"];
    let (own, way) = (format!("-env:UserInstallation={}", address(profile)), way(from, to));
    orders.extend([own.as_str(), "--convert-to", &way, "--outdir"]);
    let start = || -> Result<Child> {
        let mut command = Command::new(room.join(PROGRAM));
        command.args(&orders).arg(folder).arg(document).current_dir(room.join("program"));
        // The graphics card helps with nothing here, and looking for it takes long.
        command.env("SAL_DISABLE_OPENCL", "1").env("SAL_DISABLESKIA", "1").env("TMP", &temp).env("TEMP", &temp);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(HIDDEN_AND_BEHIND);
        let child = command.spawn()?;
        tether::tie(&child)?;
        Ok(child)
    };
    let mut child = start()?;
    let (begin, mut has_settled) = (Instant::now(), false);
    loop {
        if let Some(status) = child.try_wait()? {
            if has_settled || !status.code().is_some_and(|code| AGAIN.contains(&code)) {
                return Ok(());
            }
            has_settled = true;
            child = start()?;
        }
        let is_stopped = progress(0.0).is_break();
        if is_stopped || begin.elapsed() > LONGEST {
            child.kill()?;
            child.wait()?;
            return Err(if is_stopped { Error::Stopped } else { Error::NotByOffice("it did not go on".into()) });
        }
        thread::sleep(PAUSE);
    }
}

/// A folder as an address, whose letters may be of any language.
fn address(path: &Path) -> String {
    let mut out = "file:///".to_owned();
    for byte in path.to_string_lossy().replace(char::from(92), "/").bytes() {
        if byte.is_ascii_alphanumeric() || b"/:-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn refused(input: &Path) -> Error {
    let is_locked = || {
        let data = parts::whole(input).ok()?;
        if clerk::is_locked(&data) {
            return Some(true);
        }
        Some(Parts::open(data).ok()?.text("META-INF/manifest.xml").ok()?.contains("encryption-data"))
    };
    if is_locked().unwrap_or(false) { Error::LockedDocument } else { Error::NotByOffice("it could not read the document".into()) }
}

/// The names of the parts with macros stand in the file as they are: in the newer kinds in its list, in the older ones with two
/// bytes for each letter.
fn has_macros(input: &Path) -> bool {
    const PROJECTS: [&str; 3] = ["vbaProject.bin", "_VBA_PROJECT", "Basic/Standard/"];
    const MOST: u64 = 1 << 30;
    let mut data = Vec::new();
    let is_read = fs::File::open(input).is_ok_and(|file| file.take(MOST).read_to_end(&mut data).is_ok());
    let has = |sign: &[u8]| data.windows(sign.len()).any(|part| part == sign);
    is_read
        && PROJECTS.iter().any(|name| {
            let wide: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            has(name.as_bytes()) || has(&wide)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_any_language_have_an_address() {
        let path = ["C:", "Ayşe K", "ı%"].join(&char::from(92).to_string());
        assert_eq!(address(Path::new(&path)), "file:///C:/Ay%C5%9Fe%20K/%C4%B1%25");
    }

    #[test]
    fn a_table_becomes_a_pdf_by_its_own_way() {
        assert!(way(Kind::Xls, Kind::Pdf).starts_with("pdf:calc_pdf_Export:{\"Reduce"));
        assert!(way(Kind::Odp, Kind::Pdf).starts_with("pdf:impress"));
        assert_eq!(way(Kind::Doc, Kind::Docx), "docx");
    }
}
