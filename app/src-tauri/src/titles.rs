//! What the window shows of subtitles that go into a video, and of the code a link or a text becomes.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use converter::kind::Kind;
use converter::{qr, subtitles};
use serde::{Deserialize, Serialize};

/// More are no help to choose from.
const MOST: usize = 50;

/// The files of subtitles that lie beside a video.
#[tauri::command(async)]
pub fn beside(path: PathBuf) -> Vec<PathBuf> {
    let Some(folder) = path.parent() else { return Vec::new() };
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut found: Vec<_> =
        entries.map(|entry| entry.path()).filter(|file| is_named_so(file) && kind_of(file).is_some()).collect();
    found.sort();
    found.truncate(MOST);
    found
}

/// Asked before a file is opened to see what it is.
fn is_named_so(file: &Path) -> bool {
    let ending = file.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    ["srt", "vtt", "ass", "ssa", "sub", "sbv"].contains(&ending.as_str())
}

fn kind_of(file: &Path) -> Option<Kind> {
    Kind::of(file).ok().flatten().filter(|&kind| subtitles::is(kind))
}

/// The first words of subtitles, or nothing when the file is none.
#[tauri::command(async)]
pub fn line(path: PathBuf) -> Result<Option<String>, String> {
    let Some(kind) = kind_of(&path) else { return Ok(None) };
    let text = made(|output| subtitles::convert(&path, (kind, Kind::Txt), None, output))?;
    Ok(text.lines().map(str::trim).find(|line| !line.is_empty()).map(str::to_owned))
}

#[derive(Serialize)]
pub struct Code {
    link: String,
    /// As SVG.
    picture: String,
}

/// The code that a text or a link becomes.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    Qr,
    Bars,
    Matrix,
}

impl From<Sort> for qr::Code {
    fn from(sort: Sort) -> Self {
        match sort {
            Sort::Qr => Self::Qr(qr::Level::M),
            Sort::Bars => Self::Bars,
            Sort::Matrix => Self::Matrix,
        }
    }
}

/// The code that a link file or a short text becomes.
#[tauri::command(async)]
pub fn code(path: PathBuf, sort: Sort) -> Result<Code, String> {
    let from = Kind::of(&path).ok().flatten().unwrap_or(Kind::Txt);
    let picture = made(|output| qr::convert(&path, (from, Kind::Svg), sort.into(), output))?;
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    Ok(Code { link: link(&String::from_utf8_lossy(&bytes)).unwrap_or_default(), picture })
}

fn link(text: &str) -> Option<String> {
    let lines = text.lines().map(str::trim).skip_while(|line| !line.eq_ignore_ascii_case("[InternetShortcut]"));
    let mut values = lines.filter_map(|line| line.split_once('='));
    values.find(|(name, _)| name.trim().eq_ignore_ascii_case("url")).map(|(_, value)| value.trim().to_owned())
}

/// What the converter writes into a file that is only there to be read back.
fn made<T>(write: impl FnOnce(&Path) -> converter::error::Result<T>) -> Result<String, String> {
    static NUMBER: AtomicUsize = AtomicUsize::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let output = std::env::temp_dir().join(format!("converthing-shown-{}-{number}", std::process::id()));
    let written = write(&output).map_err(|error| error.to_string());
    let text = written.and_then(|_| fs::read_to_string(&output).map_err(|error| error.to_string()));
    let _ = fs::remove_file(&output);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_gives_its_code_and_subtitles_their_first_words() {
        let folder = std::env::temp_dir().join(format!("converthing-titles-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (url, srt) = (folder.join("a.url"), folder.join("a.srt"));
        fs::write(&url, "[InternetShortcut]\nURL=https://example.org/garden\n").unwrap();
        fs::write(&srt, "1\n00:00:01,000 --> 00:00:02,000\nLand ahead.\n").unwrap();
        let code = code(url, Sort::Qr).unwrap();
        assert_eq!((code.link.as_str(), code.picture.starts_with("<svg")), ("https://example.org/garden", true));
        assert_eq!(line(srt).unwrap().as_deref(), Some("Land ahead."));
        assert_eq!(beside(folder.join("a.mp4")), [folder.join("a.srt")]);
        fs::remove_dir_all(folder).unwrap();
    }
}
