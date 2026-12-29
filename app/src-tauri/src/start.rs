//! What the program is asked for by the words it is started with. The menu of the file explorer asks this way.
//!
//!   converthing.exe <files>                 shows them in the window
//!   converthing.exe --traces <files>        shows there what they tell beside what they show
//!   converthing.exe --to jpg <files>        converts them without it
//!   converthing.exe --under 25MB <files>    makes them small without it
//!   converthing.exe --paste jpg --named Picture <folder>   makes files there of what was copied
//!   converthing.exe --quiet                stays beside the clock when folders are watched, and ends otherwise
//!   converthing.exe --list <file> ...       the files stand in a file, one in a line, when they are too many for the words

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{fs, io};

use converter::bytes;
use converter::kind::Kind;

#[derive(Default)]
pub struct Start {
    /// With its window there and not shown, to work in it from outside.
    pub is_hidden: bool,
    /// Without any window, as when Windows starts it.
    pub is_quiet: bool,
    /// Where settings and originals are kept, when not in the usual place.
    pub data: Option<PathBuf>,
    pub wish: Option<Wish>,
    pub wants_traces: bool,
    pub paste: Option<Paste>,
    files: Vec<PathBuf>,
    list: Option<PathBuf>,
}

/// What all files of the start are to become.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wish {
    pub to: Option<Kind>,
    pub under: Option<u64>,
}

/// What was copied is to become files in this folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Paste {
    pub to: Kind,
    pub folder: PathBuf,
    /// What a picture or a text is called, which has no name of its own.
    pub named: String,
}

impl Wish {
    /// Whether the file is small enough as it is, when nothing else is asked for.
    pub fn is_met_by(&self, file: &Path) -> bool {
        let Self { to: None, under: Some(most) } = *self else { return false };
        fs::metadata(file).is_ok_and(|data| data.is_file() && data.len() <= most)
    }
}

impl Start {
    /// `folder` is where it was started. What is not understood is left alone: the files are then only shown.
    pub fn from(words: impl IntoIterator<Item = OsString>, folder: &Path) -> Self {
        let mut words = words.into_iter();
        let mut start = Self::default();
        let mut wish = Wish::default();
        let (mut pasted, mut named) = (None, None);
        while let Some(word) = words.next() {
            let mut next = || words.next().map(PathBuf::from);
            match word.to_str() {
                Some("--hidden") => start.is_hidden = true,
                Some("--quiet") => start.is_quiet = true,
                Some("--traces") => start.wants_traces = true,
                Some("--data-dir") => start.data = next(),
                Some("--list") => start.list = next(),
                Some("--to") => wish.to = next().and_then(|ending| Kind::ending(ending.to_str()?)),
                Some("--under") => wish.under = next().and_then(|size| bytes::read(size.to_str()?)),
                Some("--paste") => pasted = next().and_then(|ending| Kind::ending(ending.to_str()?)),
                Some("--named") => named = next().and_then(|name| Some(name.file_name()?.to_string_lossy().into_owned())),
                Some(other) if other.starts_with("--") => {}
                _ => start.files.push(folder.join(word)),
            }
        }
        if let Some(to) = pasted {
            let folder = start.files.pop().unwrap_or_else(|| folder.to_owned());
            start.paste = Some(Paste { to, folder, named: named.unwrap_or_else(|| "Converthing".into()) });
        }
        start.wish = Some(wish).filter(|wish| *wish != Wish::default());
        start
    }

    /// The files, also those of the list, which is gone after this.
    pub fn files(self) -> io::Result<Vec<PathBuf>> {
        let Self { mut files, list, .. } = self;
        if let Some(list) = list.filter(|list| is_ours(list)) {
            let text = fs::read_to_string(&list)?;
            fs::remove_file(list)?;
            files.extend(text.lines().filter(|line| !line.is_empty()).map(PathBuf::from));
        }
        Ok(files)
    }
}

/// Only what the menu wrote is read and removed, whatever somebody else starts the program with.
fn is_ours(list: &Path) -> bool {
    let name = list.file_name().unwrap_or_default().to_string_lossy();
    let is_in_place = list.parent().is_some_and(|folder| folder.canonicalize().ok() == std::env::temp_dir().canonicalize().ok());
    is_in_place && name.starts_with("converthing-") && name.ends_with(".list")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(words: &[&str]) -> Start {
        Start::from(words.iter().map(OsString::from), Path::new("D:/here"))
    }

    #[test]
    fn words_are_read() {
        let hidden = start(&["--data-dir", "D:/a folder", "--hidden"]);
        assert!(hidden.is_hidden && hidden.wish.is_none() && !hidden.is_quiet);
        assert!(start(&["--quiet"]).is_quiet);
        assert_eq!(hidden.data, Some("D:/a folder".into()));
        let short = start(&["--data-dir"]);
        assert!(!short.is_hidden && short.data.is_none() && short.files().unwrap().is_empty());
        let to = start(&["--to", "jpg", "D:/a.heic", "b.heic"]);
        assert_eq!(to.wish, Some(Wish { to: Some(Kind::Jpeg), under: None }));
        let traces = start(&["--traces", "a.jpg"]);
        assert!(traces.wants_traces && traces.wish.is_none() && !to.wants_traces);
        assert_eq!(to.files().unwrap(), [PathBuf::from("D:/a.heic"), "D:/here/b.heic".into()]);
        assert_eq!(start(&["--under", "25MB", "a.mov"]).wish, Some(Wish { to: None, under: Some(25_000_000) }));
    }

    #[test]
    fn a_folder_gets_what_was_copied() {
        let paste = |words: &[&str]| start(words).paste.map(|Paste { to, folder, named }| (to, folder, named));
        let words = ["--paste", "jpg", "--named", "Görsel", "D:/İğdır ışık"];
        assert_eq!(paste(&words), Some((Kind::Jpeg, "D:/İğdır ışık".into(), "Görsel".into())));
        assert_eq!(paste(&["--paste", "txt", "--named", "D:/other/Text"]), Some((Kind::Txt, "D:/here".into(), "Text".into())));
        assert_eq!(paste(&["--paste", "png", "--named", ".."]), Some((Kind::Png, "D:/here".into(), "Converthing".into())));
        assert_eq!(paste(&["--paste", "nothing", "D:/a"]), None);
    }

    #[test]
    fn a_wish_that_is_not_understood_only_shows_the_files() {
        for words in [["--to", "nothing", "a.heic"], ["--under", "much", "a.heic"], ["--other", "--to", "jpg"]] {
            let start = start(&words);
            assert!(start.wish.is_none() || words[0] == "--other", "{words:?}");
        }
        assert_eq!(start(&["--to", "nothing", "a.heic"]).files().unwrap().len(), 1);
    }

    #[test]
    fn a_thousand_names_come_whole_and_the_list_goes() {
        let list = std::env::temp_dir().join(format!("converthing-{}.list", std::process::id()));
        let names: Vec<_> = (0..1000).map(|place| PathBuf::from(format!("D:/İğdır ışık 照片/a & b, {place} %20.heic"))).collect();
        fs::write(&list, names.iter().map(|name| format!("{}\r\n", name.display())).collect::<String>()).unwrap();
        assert_eq!(start(&["--to", "jpg", "--list", list.to_str().unwrap()]).files().unwrap(), names);
        assert!(!list.exists());
    }

    #[test]
    fn a_list_that_is_not_ours_is_neither_read_nor_removed() {
        let folder = std::env::temp_dir().join(format!("converthing-foreign-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for list in [folder.join("converthing-1.list"), std::env::temp_dir().join(format!("diary-{}.txt", std::process::id()))] {
            fs::write(&list, "D:/a.heic").unwrap();
            assert!(start(&["--list", list.to_str().unwrap()]).files().unwrap().is_empty());
            assert!(list.exists());
            fs::remove_file(list).unwrap();
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
