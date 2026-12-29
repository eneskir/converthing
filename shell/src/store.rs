//! Changes a file where it lies and keeps the original, so that a stop at any moment can be put right and every change undone.

use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use converter::convert::{Goal, Job, convert};
use converter::error::Error as Refusal;
use converter::kind::Kind;
use converter::media::Progress;
use converter::place::{Part, patiently};
use converter::traces::{self, Trace};
use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Convert(#[from] converter::error::Error),
    #[error("another program is using the file")]
    InUse,
    /// The next start tries again.
    #[error("another program is using the file, so it does not have its old name yet")]
    StillHeld,
    #[error("the file changed meanwhile")]
    Changed,
    #[error("a file with the old name is there")]
    OldNameTaken,
}

/// One change. It is written down before anything is touched.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub old: PathBuf,
    pub new: PathBuf,
    #[serde(with = "kind_text")]
    pub from: Kind,
    #[serde(with = "kind_text")]
    pub to: Kind,
    pub losses: Vec<String>,
    /// The result as it was left, once the change is complete.
    pub made: Option<Stamp>,
    /// In a folder of its own, so that no name of an original can be one of ours.
    kept: PathBuf,
    /// A folder beside the file, on the same disk, where the result is made.
    workshop: PathBuf,
}

impl Entry {
    /// When it began, in milliseconds since 1970.
    pub fn when(&self) -> u64 {
        self.id.split_once('-').and_then(|(time, _)| time.parse().ok()).unwrap_or(0)
    }
}

/// Tells whether someone changed a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    bytes: u64,
    changed: SystemTime,
}

impl Stamp {
    /// Of a result that cannot be told from what somebody made: no file has it.
    const UNSURE: Self = Self { bytes: u64::MAX, changed: UNIX_EPOCH };

    fn of(path: &Path) -> io::Result<Self> {
        let data = fs::metadata(path)?;
        Ok(Self { bytes: data.len(), changed: data.modified()? })
    }
}

/// What the last start left behind.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Mended {
    pub mended: usize,
    /// Another program still holds a file; the next call tries again.
    pub waiting: usize,
}

const MAY_TELL: &str = "hidden information could not be taken out";

/// The originals and the list of changes, in a folder of their own, which is made with the first change.
pub struct Store {
    folder: PathBuf,
    /// What results are not to tell beside what they show.
    unwanted: Mutex<Vec<Trace>>,
    clearing: Mutex<()>,
    /// Called at each step of a change. The checks end the program there.
    pub at_step: fn(u8),
}

impl Store {
    pub fn open(folder: PathBuf) -> Self {
        Self { folder, unwanted: Mutex::default(), clearing: Mutex::default(), at_step: |_| {} }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn files(&self) -> io::Result<Vec<PathBuf>> {
        match fs::read_dir(&self.folder) {
            Ok(files) => files.map(|file| Ok(file?.path())).collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub fn leave_out(&self, unwanted: Vec<Trace>) {
        *self.unwanted.lock().unwrap_or_else(PoisonError::into_inner) = unwanted;
    }

    /// How many bytes the originals take.
    pub fn weight(&self) -> io::Result<u64> {
        let kept = self.entries()?.into_iter().filter(|entry| entry.made.is_some());
        Ok(kept.filter_map(|entry| fs::metadata(entry.kept).ok()).map(|data| data.len()).sum())
    }

    /// Hands the originals of changes that began before this moment, in milliseconds since 1970, to `throw`, each under its own
    /// name. Those changes cannot be undone any more.
    pub fn clear(&self, before: u64, throw: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
        let _alone = self.clearing.lock().unwrap_or_else(PoisonError::into_inner);
        for entry in self.entries()?.into_iter().filter(|entry| entry.made.is_some() && entry.when() < before) {
            let folder = self.folder.join(&entry.id);
            let named = folder.join(entry.old.file_name().unwrap_or(entry.id.as_ref()));
            // Earlier versions kept them all in one folder.
            if entry.kept != named && entry.kept.exists() {
                fs::create_dir_all(&folder)?;
                fs::rename(&entry.kept, &named)?;
            }
            if named.exists()
                && let Err(error) = throw(&named)
            {
                if entry.kept != named {
                    fs::rename(&named, &entry.kept)?;
                    fs::remove_dir(&folder)?;
                }
                return Err(error);
            }
            gone(&self.page(&entry.id))?;
            let _ = fs::remove_dir(&folder);
        }
        Ok(())
    }

    fn page(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.json"))
    }

    fn write(&self, entry: &Entry) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let part = self.folder.join(format!("{}.json.part", entry.id));
        let file = File::create(&part)?;
        serde_json::to_writer(&file, entry)?;
        file.sync_all()?;
        fs::rename(part, self.page(&entry.id))
    }

    /// Every change that can be undone or is under way, the oldest first.
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        let mut all = Vec::new();
        for path in self.files()? {
            if path.extension().is_some_and(|ending| ending == "json") {
                all.extend(fs::read(path).ok().and_then(|text| serde_json::from_slice::<Entry>(&text).ok()));
            }
        }
        all.sort_by(|one: &Entry, other| one.id.cmp(&other.id));
        Ok(all)
    }

    /// `new` is the file under its new name, and still what it was under the `old` one. On an error it has its old name back.
    pub fn change(&self, old: &Path, new: &Path, from: Kind, to: Kind, progress: Progress) -> Result<Entry> {
        let id = new_id();
        let mut entry = Entry {
            kept: self.folder.join(&id).join(old.file_name().unwrap_or(id.as_ref())),
            workshop: new.with_file_name(format!("~{id}")),
            id,
            old: old.into(),
            new: new.into(),
            from,
            to,
            losses: Vec::new(),
            made: None,
        };
        (self.at_step)(1);
        let done = self.write(&entry).map_err(Error::from).and_then(|()| self.run(&mut entry, progress));
        if let Err(error) = done {
            return Err(self.mend(entry).map_or(Error::StillHeld, |()| error));
        }
        (self.at_step)(7);
        entry.made = Some(Stamp::of(new)?);
        self.write(&entry)?;
        Ok(entry)
    }

    fn run(&self, entry: &mut Entry, progress: Progress) -> Result<()> {
        (self.at_step)(2);
        quiet(&entry.new)?;
        let before = Stamp::of(&entry.new)?;
        fs::create_dir(&entry.workshop)?;
        let job = Job { input: entry.new.clone(), name: "result".into() };
        let mut goal = Goal { kind: Some(entry.to), only_first: true, ..Goal::default() };
        let unwanted = self.unwanted.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if !unwanted.is_empty() && traces::can(entry.to) {
            goal.untold.clone_from(&unwanted);
        }
        let report = convert(&job, &entry.workshop, false, &goal, progress)?;
        // Nothing can be taken out of a few kinds. Who counts on it has to know.
        let may_tell = goal.untold.is_empty()
            && traces::can(entry.from)
            && traces::of(&entry.new).is_ok_and(|told| told.iter().any(|found| unwanted.contains(&found.trace)));
        (self.at_step)(3);
        if Kind::of(&report.output)? != Some(entry.to) {
            return Err(converter::error::Error::Broken.into());
        }
        let held = held(&entry.new)?;
        if Stamp::of(&entry.new)? != before {
            return Err(Error::Changed);
        }
        fs::create_dir_all(self.folder.join(&entry.id))?;
        copied(&entry.new, &entry.kept)?.finish(&entry.kept, false)?;
        (self.at_step)(4);
        entry.losses = report.losses.into_iter().map(|loss| loss.what).collect();
        entry.losses.extend(may_tell.then(|| MAY_TELL.to_owned()));
        self.write(entry)?;
        (self.at_step)(5);
        // Some programs put a new file in the place of the old one, which nothing holds up.
        if Stamp::of(&entry.new)? != before {
            gone(&entry.kept)?;
            return Err(Error::Changed);
        }
        drop(held);
        patiently(|| fs::rename(&report.output, &entry.new))?;
        (self.at_step)(6);
        let _ = fs::remove_dir_all(&entry.workshop);
        Ok(())
    }

    /// Puts right what a stop left behind. A finished swap is finished, an unfinished one gets its old name back.
    pub fn recover(&self) -> io::Result<Mended> {
        let mut told = Mended::default();
        for entry in self.entries()?.into_iter().filter(|entry| entry.made.is_none()) {
            if self.mend(entry).is_ok() { told.mended += 1 } else { told.waiting += 1 }
        }
        for path in self.files()? {
            let is_half_a_page = path.to_str().is_some_and(|path| path.ends_with(".json.part"));
            if is_half_a_page && fs::remove_file(path).is_err() {
                told.waiting += 1;
            }
        }
        Ok(told)
    }

    /// Lets go of a kept original only where the same file is seen in the folder, or is put there again.
    fn mend(&self, mut entry: Entry) -> Result<()> {
        let inside = match Kind::of(&entry.new) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            inside => inside.unwrap_or(None),
        };
        if entry.workshop.exists() {
            fs::remove_dir_all(&entry.workshop)?;
        }
        let is_kept = entry.kept.exists();
        if is_kept && inside == Some(entry.to) {
            entry.made = Some(Stamp::of(&entry.new)?);
            return Ok(self.write(&entry)?);
        }
        let is_first = inside == Some(entry.from) && (!is_kept || is_same(&entry.new, &entry.kept)?);
        if is_kept && !is_first {
            // The result went elsewhere, or somebody put something else there.
            if entry.old.exists() {
                entry.made = Some(Stamp::UNSURE);
                return Ok(self.write(&entry)?);
            }
            copied(&entry.kept, &entry.old)?.finish(&entry.old, false)?;
        } else if is_first && !entry.old.exists() {
            patiently(|| fs::rename(&entry.new, &entry.old))?;
        }
        self.forget(&entry)
    }

    /// Brings the original back under its old name. The result goes away, unless someone changed it since.
    pub fn undo(&self, entry: &Entry) -> Result<()> {
        if entry.old.exists() {
            return Err(Error::OldNameTaken);
        }
        copied(&entry.kept, &entry.old)?.finish(&entry.old, false).map_err(|error| match error {
            Refusal::OutputExists(_) => Error::OldNameTaken,
            _ => error.into(),
        })?;
        if entry.made.is_some() && entry.made == Stamp::of(&entry.new).ok() {
            patiently(|| gone(&entry.new))?;
        }
        self.forget(entry)
    }

    /// The change that a rename from `old` to `new` turns back: the result, untouched, got the name of its original.
    pub fn turned_back(&self, old: &Path, new: &Path) -> Option<Entry> {
        let stamp = Stamp::of(new).ok()?;
        let entries = self.entries().ok()?;
        entries.into_iter().rev().find(|entry| entry.new == old && entry.old == new && entry.made == Some(stamp))
    }

    /// Puts the original in the place of its result, which got the old name by hand, unless somebody changed it since.
    pub fn take_back(&self, entry: &Entry) -> Result<()> {
        quiet(&entry.old)?;
        let original = copied(&entry.kept, &entry.old)?;
        if entry.made != Some(Stamp::of(&entry.old)?) {
            return Err(Error::Changed);
        }
        original.finish(&entry.old, true)?;
        self.forget(entry)
    }

    fn forget(&self, entry: &Entry) -> Result<()> {
        gone(&entry.kept)?;
        match fs::remove_dir_all(self.folder.join(&entry.id)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        Ok(gone(&self.page(&entry.id))?)
    }
}

/// Whether a file lies in a folder where a result is being made.
pub fn is_in_workshop(path: &Path) -> bool {
    let of_ours = |name: &str| {
        let parts = name.strip_prefix('~').and_then(|id| id.split_once('-'));
        parts.is_some_and(|(time, serial)| {
            time.len() >= 13
                && serial.len() >= 4
                && [time, serial].iter().all(|part| part.bytes().all(|byte| byte.is_ascii_digit()))
        })
    };
    path.parent().into_iter().flat_map(Path::components).any(|part| part.as_os_str().to_str().is_some_and(of_ours))
}

fn new_id() -> String {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    format!("{now}-{:04}", SERIAL.fetch_add(1, Ordering::Relaxed))
}

/// A copy beside `to`, all of it on the disk, that still has to get its name.
fn copied(from: &Path, to: &Path) -> Result<Part> {
    let part = Part::of(to)?;
    fs::copy(from, &part.0)?;
    OpenOptions::new().write(true).open(&part.0)?.sync_all()?;
    Ok(part)
}

fn is_same(one: &Path, other: &Path) -> io::Result<bool> {
    const BLOCK: u64 = 1 << 20;
    let (one, other) = (File::open(one)?, File::open(other)?);
    if one.metadata()?.len() != other.metadata()?.len() {
        return Ok(false);
    }
    let (mut left, mut right) = (Vec::new(), Vec::new());
    loop {
        left.clear();
        right.clear();
        (&one).take(BLOCK).read_to_end(&mut left)?;
        (&other).take(BLOCK).read_to_end(&mut right)?;
        if left != right || left.is_empty() {
            return Ok(left == right);
        }
    }
}

fn gone(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Waits until no program holds the file.
fn quiet(path: &Path) -> Result<()> {
    opened(path, 0).map(drop)
}

/// As long as it is open, others can read the file and cannot write to it.
fn held(path: &Path) -> Result<File> {
    const READ_AND_MOVE: u32 = 1 | 4;
    opened(path, READ_AND_MOVE)
}

fn opened(path: &Path, others_may: u32) -> Result<File> {
    let file = Cell::new(None);
    let open = || OpenOptions::new().read(true).share_mode(others_may).open(path).map(|open| file.set(Some(open)));
    patiently(open).map_err(|error| if error.kind() == io::ErrorKind::NotFound { error.into() } else { Error::InUse })?;
    file.take().ok_or(Error::InUse)
}

/// A kind is written as its first ending, which stays readable when the list of kinds grows.
mod kind_text {
    use converter::kind::Kind;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(kind: &Kind, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(kind.endings()[0])
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Kind, D::Error> {
        let ending = String::deserialize(deserializer)?;
        Kind::ending(&ending).ok_or_else(|| D::Error::custom(format!("no kind ends with {ending}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workshop_is_told_from_the_folders_of_others() {
        let workshop = format!("~{}", new_id());
        assert!(is_in_workshop(&Path::new("C:/Pictures").join(&workshop).join("result.jpg")));
        for other in ["C:/Pictures/~2026-0001/a.jpg", "C:/~old/a.jpg", "C:/Pictures/a.jpg"] {
            assert!(!is_in_workshop(Path::new(other)), "{other}");
        }
        assert!(!is_in_workshop(&Path::new("C:/Pictures").join(workshop)));
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n and its dots";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe0 and its dots";

    /// A store in a new folder, and a change in it that was stopped after the swap: `now` is what lies there under the new name.
    fn stopped(name: &str, now: Option<&[u8]>) -> (Store, Entry) {
        let folder = std::env::temp_dir().join(format!("converthing-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let store = Store::open(folder.join("store"));
        let id = new_id();
        let entry = Entry {
            kept: store.folder.join(&id).join("photo.json"),
            workshop: folder.join(format!("~{id}")),
            id,
            old: folder.join("photo.json"),
            new: folder.join("photo.jpg"),
            from: Kind::Png,
            to: Kind::Jpeg,
            losses: Vec::new(),
            made: None,
        };
        fs::create_dir_all(entry.kept.parent().unwrap()).unwrap();
        fs::write(&entry.kept, PNG).unwrap();
        store.write(&entry).unwrap();
        now.into_iter().for_each(|now| fs::write(&entry.new, now).unwrap());
        (store, entry)
    }

    #[test]
    fn an_original_goes_only_when_it_is_seen_elsewhere() {
        let done = Mended { mended: 1, waiting: 0 };
        // The result went elsewhere: the original is there again.
        let (store, entry) = stopped("moved", None);
        assert_eq!(store.recover().unwrap(), done);
        assert_eq!(fs::read(&entry.old).unwrap(), PNG);
        assert_eq!(store.files().unwrap(), Vec::<PathBuf>::new());
        fs::remove_dir_all(store.folder.parent().unwrap()).unwrap();

        // Something else has its name, and the old name is taken: it stays among the kept ones, and can still be undone.
        for now in [Some(&b"notes"[..]), Some(b"\x89PNG\r\n\x1a\n of another"), None] {
            let (store, entry) = stopped("taken", now);
            fs::write(&entry.old, "of somebody").unwrap();
            assert_eq!(store.recover().unwrap(), done);
            assert_eq!(fs::read(&entry.kept).unwrap(), PNG);
            fs::remove_file(&entry.old).unwrap();
            store.undo(&store.entries().unwrap()[0]).unwrap();
            assert_eq!(fs::read(&entry.old).unwrap(), PNG);
            assert_eq!(fs::read(&entry.new).ok().as_deref(), now, "what somebody put there stays");
            fs::remove_dir_all(store.folder.parent().unwrap()).unwrap();
        }

        // Nobody can look into it: the next start tries again.
        let (store, entry) = stopped("held", Some(JPEG));
        let alone = OpenOptions::new().read(true).share_mode(0).open(&entry.new).unwrap();
        assert_eq!(store.recover().unwrap(), Mended { mended: 0, waiting: 1 });
        assert_eq!(fs::read(&entry.kept).unwrap(), PNG);
        drop(alone);
        assert_eq!(store.recover().unwrap(), done);
        assert_eq!(store.entries().unwrap()[0].made, Some(Stamp::of(&entry.new).unwrap()));
        fs::remove_dir_all(store.folder.parent().unwrap()).unwrap();
    }

    #[test]
    fn an_original_takes_nobodys_place() {
        let (store, _) = stopped("place", Some(JPEG));
        store.recover().unwrap();
        let entry = store.entries().unwrap().remove(0);
        let part = entry.old.with_added_extension("part");
        fs::write(&part, "of a browser").unwrap();
        // The result, under its old name again, was changed after the watcher saw it.
        fs::write(&entry.old, "a newer version").unwrap();
        assert!(matches!(store.take_back(&entry), Err(Error::Changed)));
        assert_eq!(fs::read(&entry.old).unwrap(), b"a newer version");
        fs::remove_file(&entry.old).unwrap();
        store.undo(&entry).unwrap();
        assert_eq!([fs::read(&entry.old).unwrap(), fs::read(&part).unwrap()], [PNG, b"of a browser"]);
        assert!(!entry.new.exists());
        fs::remove_dir_all(store.folder.parent().unwrap()).unwrap();
    }

    #[test]
    fn every_kind_is_read_as_it_was_written() {
        for &kind in Kind::ALL {
            assert_eq!(Kind::ending(kind.endings()[0]), Some(kind));
        }
    }
}
