//! Files whose new ending is a slip of the hand. They are kept in mind until somebody puts them right.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slip {
    /// The last name that had a right ending.
    pub old: PathBuf,
    pub new: PathBuf,
    /// Milliseconds since 1970.
    pub when: u64,
}

pub struct Slips {
    page: PathBuf,
    all: Mutex<Vec<Slip>>,
}

impl Slips {
    /// `page` is the file they are written to.
    pub fn open(page: PathBuf) -> Self {
        let all = fs::read(&page).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
        Self { page, all: Mutex::new(all) }
    }

    fn now(&self) -> MutexGuard<'_, Vec<Slip>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A list that cannot be written is still kept until the program ends.
    fn write(&self, all: &[Slip]) {
        let part = self.page.with_extension("part");
        let written = serde_json::to_vec(all).map_err(io::Error::from).and_then(|text| fs::write(&part, text));
        let _ = written.and_then(|()| fs::rename(part, &self.page));
    }

    pub fn add(&self, old: &Path, new: &Path) {
        let when = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        self.put_back(Slip { old: old.into(), new: new.into(), when: when.try_into().unwrap_or(u64::MAX) });
    }

    pub fn put_back(&self, slip: Slip) {
        let mut all = self.now();
        all.retain(|other| other.new != slip.new && other.new.is_file());
        all.push(slip);
        self.write(&all);
    }

    /// The slip of the file that has this name, which is then no longer known.
    pub fn take(&self, new: &Path) -> Option<Slip> {
        let mut all = self.now();
        let place = all.iter().position(|slip| slip.new == new)?;
        let slip = all.remove(place);
        self.write(&all);
        Some(slip)
    }

    /// Those whose file is still there, the newest first.
    pub fn all(&self) -> Vec<Slip> {
        self.now().iter().rev().filter(|slip| slip.new.is_file()).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slips_are_known_until_they_are_put_right_or_their_file_is_gone() {
        let folder = std::env::temp_dir().join(format!("converthing-slips-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let [first, second] = ["a.kpg", "b.pgn"].map(|name| folder.join(name));
        [&first, &second].into_iter().for_each(|path| fs::write(path, "x").unwrap());
        let open = || Slips::open(folder.join("slips.json"));
        let names = |slips: &Slips| slips.all().into_iter().map(|slip| slip.new).collect::<Vec<_>>();
        open().add(&folder.join("a.png"), &first);
        open().add(&folder.join("b.jpg"), &second);
        assert_eq!(names(&open()), [second.clone(), first.clone()]);
        assert_eq!(open().take(&first).unwrap().old, folder.join("a.png"));
        assert_eq!(open().take(&first), None);
        assert_eq!(names(&open()), std::slice::from_ref(&second));
        fs::remove_file(second).unwrap();
        assert!(names(&open()).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }
}
