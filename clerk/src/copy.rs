//! The document that the program gets to see.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs, io, process};

const FOLDERS: &str = "converthing-office-";

/// A copy at a path that never was before. Word knows a document that it was ended with by its path, and asks on the
/// screen before it opens that one again. The name stays, since a page can have it in its margin.
pub struct Copy {
    folder: PathBuf,
    pub path: PathBuf,
}

impl Copy {
    /// Only for the one whose turn it is: whatever others left behind goes away.
    pub fn of(document: &Path, name: &OsStr) -> io::Result<Self> {
        let place = env::temp_dir();
        for entry in fs::read_dir(&place)?.flatten() {
            if is_ours(&entry.file_name().to_string_lossy()) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let folder = place.join(format!("{FOLDERS}{}-{now}", process::id()));
        fs::create_dir(&folder)?;
        let copy = Self { path: folder.join(name), folder };
        fs::copy(document, &copy.path)?;
        Ok(copy)
    }

    /// Where the program puts what it writes. It adds an ending of its own to a name that has another one.
    pub fn result(&self, ending: &str) -> PathBuf {
        self.folder.join(format!("result of converthing.{ending}"))
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// The name has the two numbers that `Copy::of` gives, and nothing else.
fn is_ours(folder: &str) -> bool {
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|sign| sign.is_ascii_digit());
    folder
        .strip_prefix(FOLDERS)
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(one, other)| is_number(one) && is_number(other))
}

/// Whether a document that did not open is one with a password. The programs say so only in the language they speak.
pub fn is_locked(document: &[u8]) -> bool {
    let has = |sign: &[u8]| document.windows(sign.len()).any(|part| part == sign);
    let newer: Vec<u8> = "EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes).collect();
    // What a PowerPoint file up to 2003 says of its user when it is locked.
    const SHOW: [u8; 4] = 0xF3D1_C4DF_u32.to_le_bytes();
    is_locked_book(document) || document.starts_with(b"\xD0\xCF\x11\xE0") && (has(&newer) || has(&SHOW))
}

/// An Excel file up to 2003: right after its first record, or after the one that forbids writing, comes that of the password.
fn is_locked_book(document: &[u8]) -> bool {
    const START: [u8; 6] = [0x09, 0x08, 0x10, 0x00, 0x00, 0x06];
    const WHOLE: usize = 20;
    const NO_WRITING: &[u8] = &[0x86, 0x00, 0x00, 0x00];
    const PASSWORD: &[u8] = &[0x2F, 0x00];
    document.windows(START.len()).enumerate().filter(|(_, part)| *part == START).any(|(at, _)| {
        let next = document.get(at + WHOLE..).unwrap_or_default();
        next.strip_prefix(NO_WRITING).unwrap_or(next).starts_with(PASSWORD)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_has_the_name_and_a_path_of_its_own_and_goes_away() {
        let document = env::temp_dir().join(format!("converthing-copy-{}", process::id()));
        fs::write(&document, "words").unwrap();
        let name = OsStr::new("Offer ışık.docx");
        let first = Copy::of(&document, name).unwrap();
        assert_eq!(first.path.file_name(), Some(name));
        assert_eq!(fs::read(&first.path).unwrap(), b"words");
        let left_behind = first.path.clone();
        std::mem::forget(first);
        let second = Copy::of(&document, name).unwrap();
        assert_ne!(second.path, left_behind);
        assert!(!left_behind.exists());
        let path = second.path.clone();
        drop(second);
        assert!(!path.exists() && document.exists());
        fs::remove_file(document).unwrap();
    }

    #[test]
    fn only_folders_that_were_made_here_go_away() {
        assert!(is_ours("converthing-office-412-1790000000000000000"));
        for other in [
            "converthing-office-test 1",
            "converthing-office-",
            "converthing-office-1-",
            "converthing-office-1-2-3",
            "office-1-2",
        ] {
            assert!(!is_ours(other), "{other}");
        }
    }

    #[test]
    fn a_password_is_seen_in_an_old_book() {
        let book = |next: &[u8]| [&[0; 512][..], &[0x09, 0x08, 0x10, 0x00, 0x00, 0x06], &[0; 14], next].concat();
        assert!(is_locked(&book(&[0x2F, 0x00, 0x36])));
        assert!(is_locked(&book(&[0x86, 0x00, 0x00, 0x00, 0x2F, 0x00])));
        assert!(!is_locked(&book(&[0xE1, 0x00, 0x02])));
        assert!(!is_locked(b"PK\x03\x04"));
    }
}
