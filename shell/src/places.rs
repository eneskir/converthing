//! Folders that are more than a folder on this computer. There a new file is sent on, or taken from others.

use std::ffi::OsString;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};

use serde_json::Value;

use crate::windows::is_remote_drive;

/// Windows fetches such a file from the cloud when it is opened.
const COMES_WHEN_OPENED: u32 = 0x0004_0000 | 0x0040_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Here,
    Network,
    Cloud,
}

/// The folders that OneDrive, Dropbox and iCloud keep in step.
pub struct Clouds(Vec<String>);

impl Clouds {
    pub fn of_this_computer() -> Self {
        let dropbox = ["LOCALAPPDATA", "APPDATA"]
            .into_iter()
            .filter_map(|name| fs::read(PathBuf::from(std::env::var_os(name)?).join("Dropbox/info.json")).ok());
        Self::found(|name| std::env::var_os(name), dropbox)
    }

    fn found(setting: impl Fn(&str) -> Option<OsString>, dropbox: impl Iterator<Item = Vec<u8>>) -> Self {
        let onedrive = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].into_iter().filter_map(&setting).map(PathBuf::from);
        let icloud = setting("USERPROFILE").map(|home| PathBuf::from(home).join("iCloudDrive"));
        let dropbox = dropbox.filter_map(|told| serde_json::from_slice::<Value>(&told).ok()).flat_map(|told| {
            let accounts: Vec<_> = told.as_object().map(|all| all.values().cloned().collect()).unwrap_or_default();
            accounts.into_iter().filter_map(|account| Some(PathBuf::from(account.get("path")?.as_str()?)))
        });
        let all = onedrive.chain(icloud).chain(dropbox).filter(|folder| !folder.as_os_str().is_empty());
        Self(all.map(|folder| plain(&folder)).collect())
    }

    /// Asks a network drive nothing: a name alone can make Windows sign in to a foreign computer.
    pub fn place(&self, path: &Path) -> Place {
        match path.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) if !is_remote_drive(letter) => {}
                _ => return Place::Network,
            },
            _ => return Place::Network,
        }
        let name = plain(path);
        let inside = |folder: &String| {
            name.strip_prefix(folder.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with(std::path::MAIN_SEPARATOR))
        };
        if self.0.iter().any(inside) || is_away(path) { Place::Cloud } else { Place::Here }
    }
}

/// Whether Windows fetches a file from the cloud once something reads it.
pub fn is_away(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|data| data.file_attributes() & COMES_WHEN_OPENED != 0)
}

/// One way to write each path, so that two of them can be compared as text.
fn plain(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', r"\");
    text.trim_start_matches(r"\\?\").trim_end_matches('\\').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clouds() -> Clouds {
        let setting = |name: &str| match name {
            "OneDrive" => Some(r"C:\Users\Someone\OneDrive".into()),
            "USERPROFILE" => Some(r"C:\Users\Someone".into()),
            _ => None,
        };
        let dropbox = br#"{"personal": {"path": "D:\\Dropbox", "host": 1}, "business": {"path": "D:\\Work (Dropbox)"}}"#;
        Clouds::found(setting, [dropbox.to_vec(), b"not json".to_vec()].into_iter())
    }

    #[test]
    fn what_is_kept_in_step_is_told_from_what_is_here() {
        for path in [
            r"C:\Users\Someone\OneDrive\a.jpg",
            r"c:\users\SOMEONE\onedrive",
            r"\\?\C:\Users\Someone\OneDrive\Pictures\a.jpg",
            "C:/Users/Someone/iCloudDrive/a.jpg",
            r"C:\Users\Someone\OneDrive\",
        ] {
            assert_eq!(clouds().place(Path::new(path)), Place::Cloud, "{path}");
        }
        for path in [r"C:\Users\Someone\OneDrive old\a.jpg", r"C:\Users\Someone\Pictures\a.jpg"] {
            assert_eq!(clouds().place(Path::new(path)), Place::Here, "{path}");
        }
    }

    #[test]
    fn every_dropbox_account_counts() {
        assert!(clouds().0.contains(&r"d:\dropbox".to_owned()) && clouds().0.contains(&r"d:\work (dropbox)".to_owned()));
    }

    #[test]
    fn other_computers_are_never_asked() {
        for path in [r"\\server\share\a.jpg", r"\\?\UNC\server\share\a.jpg", r"\\.\pipe\a", "a.jpg"] {
            assert_eq!(clouds().place(Path::new(path)), Place::Network, "{path}");
        }
    }
}
