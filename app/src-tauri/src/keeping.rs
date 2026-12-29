//! Watches the folders where a new ending converts a file, and knows what was changed there.

use std::fs;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use converter::convert::meant;
use converter::kind::Kind;
use converter::place::put;
use converter::traces::Trace;
use serde::{Deserialize, Serialize};
use shell::keeper::{Keeper, Senses, Tell};
use shell::places::{Clouds, Place};
use shell::slips::Slips;
use shell::startup::{self, Startup};
use shell::store::{Entry, Store};

use crate::desk::{allowed, free_file, plain};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    watches: bool,
    folders: Vec<PathBuf>,
    /// Without one the window speaks as Windows does.
    language: Option<String>,
    /// Without one the window looks as Windows does.
    theme: Option<Look>,
    /// Where results go; without one next to their originals.
    save_in: Option<PathBuf>,
    /// What renamed files are not to tell any more, beside what they show.
    untold: Vec<Trace>,
    /// For how many days the originals of renamed files are kept; without a number for ever.
    kept_for: Option<u16>,
    /// Whether files can be dropped at the edge of the screen.
    edge: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Look {
    Light,
    Dark,
}

/// The settings with what became of each folder.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    watches: bool,
    folders: Vec<Folder>,
    language: Option<String>,
    theme: Option<Look>,
    save_in: Option<PathBuf>,
    untold: Vec<Trace>,
    kept_for: Option<u16>,
    edge: bool,
    /// How many bytes the originals take.
    kept: u64,
    kept_in: PathBuf,
    /// None when it cannot start with Windows.
    startup: Option<Startup>,
}

#[derive(Serialize)]
struct Folder {
    path: PathBuf,
    state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum State {
    Fine,
    Cloud,
    Network,
    Gone,
}

/// A change that can be undone.
#[derive(Serialize)]
pub struct Past {
    id: String,
    old: PathBuf,
    new: PathBuf,
    /// Milliseconds since 1970.
    when: u64,
    losses: Vec<String>,
}

/// A file that got an ending which is none.
#[derive(Serialize)]
pub struct Slip {
    old: PathBuf,
    pub new: PathBuf,
    /// Milliseconds since 1970.
    when: u64,
    /// The endings it was probably meant to have.
    meant: Vec<&'static str>,
}

pub struct Keeping {
    store: Arc<Store>,
    slips: Arc<Slips>,
    /// The files that got another name here, with the one they had.
    renames: Slips,
    is_stopping: AtomicBool,
    /// Held as long as a slip is mended.
    mending: Mutex<()>,
    page: PathBuf,
    senses: Senses,
    tell: Tell,
    now: Mutex<(Settings, Option<Keeper>)>,
    /// Held as long as the settings change.
    changing: Mutex<()>,
}

impl Keeping {
    /// `folder` is for this program alone, and goes with it when Windows takes a program of the Store off; `originals` stays.
    /// `usual` are the folders that are watched when somebody first asks for it.
    pub fn open(folder: &Path, originals: PathBuf, usual: Vec<PathBuf>, senses: Senses, tell: Tell) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let store = Arc::new(Store::open(originals));
        store.recover()?;
        let slips = Arc::new(Slips::open(folder.join("slips.json")));
        let page = folder.join("settings.json");
        let settings = match fs::read(&page) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or_default(),
            Err(_) => Settings { folders: usual, ..Settings::default() },
        };
        store.leave_out(settings.untold.clone());
        let keeping = Self {
            store,
            slips,
            renames: Slips::open(folder.join("renames.json")),
            is_stopping: AtomicBool::default(),
            mending: Mutex::default(),
            page,
            senses,
            tell,
            now: Mutex::default(),
            changing: Mutex::default(),
        };
        let keeper = keeping.keeper(&settings)?;
        *keeping.now() = (settings, keeper);
        Ok(keeping)
    }

    fn now(&self) -> MutexGuard<'_, (Settings, Option<Keeper>)> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keeper(&self, settings: &Settings) -> io::Result<Option<Keeper>> {
        if !settings.watches {
            return Ok(None);
        }
        let clouds = Clouds::of_this_computer();
        let fine = settings.folders.iter().filter(|folder| state(&clouds, folder) == State::Fine).cloned().collect();
        Keeper::start(self.store.clone(), self.slips.clone(), outermost(fine), self.senses, self.tell.clone()).map(Some)
    }

    /// Returns when nothing is watched any more, and no change is under way.
    pub fn stop(&self) {
        self.is_stopping.store(true, Ordering::Relaxed);
        drop(self.mending.lock().unwrap_or_else(PoisonError::into_inner));
        let _alone = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        self.end_keeper();
    }

    /// It waits for work that ends, and the end of work asks for the settings, so nobody may hold them meanwhile.
    fn end_keeper(&self) {
        let keeper = self.now().1.take();
        drop(keeper);
    }

    pub fn watches(&self) -> bool {
        self.now().0.watches
    }

    pub fn has_edge(&self) -> bool {
        self.now().0.edge
    }

    pub fn theme(&self) -> Option<Look> {
        self.now().0.theme
    }

    /// Where results go, when not beside their originals.
    pub fn save_in(&self) -> Option<PathBuf> {
        self.now().0.save_in.clone()
    }

    /// What belongs to this program alone.
    pub fn folder(&self) -> &Path {
        self.page.parent().unwrap_or(&self.page)
    }

    pub fn language(&self) -> Option<String> {
        self.now().0.language.clone()
    }

    pub fn shown(&self) -> Shown {
        let Settings { watches, folders, language, theme, save_in, untold, kept_for, edge } = self.now().0.clone();
        let clouds = Clouds::of_this_computer();
        let folders = folders.into_iter().map(|path| Folder { state: state(&clouds, &path), path }).collect();
        Shown {
            watches,
            folders,
            language,
            theme,
            save_in,
            untold,
            kept_for,
            edge,
            kept: self.store.weight().unwrap_or(0),
            kept_in: self.store.folder().to_owned(),
            startup: startup::now(),
        }
    }

    pub fn change(&self, settings: Settings) -> io::Result<Shown> {
        let _alone = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let part = self.page.with_extension("part");
        fs::write(&part, serde_json::to_vec_pretty(&settings)?)?;
        fs::rename(part, &self.page)?;
        self.store.leave_out(settings.untold.clone());
        let before = std::mem::replace(&mut self.now().0, settings.clone());
        if (settings.watches, &settings.folders) != (before.watches, &before.folders) {
            self.end_keeper();
            let keeper = self.keeper(&settings)?;
            self.now().1 = keeper;
        }
        Ok(self.shown())
    }

    /// Moves the originals that were kept long enough to the Recycle Bin.
    pub fn tidy(&self) -> io::Result<()> {
        let Some(days) = self.now().0.kept_for else { return Ok(()) };
        let age = Duration::from_secs(u64::from(days) * 24 * 60 * 60);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        self.store.clear(now.saturating_sub(age).as_millis() as u64, shell::dialog::recycle)
    }

    /// The newest first.
    pub fn past(&self) -> io::Result<Vec<Past>> {
        let done = self.store.entries()?.into_iter().rev().filter(|entry| entry.made.is_some());
        let named = self.renames.all().into_iter().map(|one| Past {
            id: format!("{NAMED}{}", one.new.display()),
            old: one.old,
            new: one.new,
            when: one.when,
            losses: Vec::new(),
        });
        let done =
            done.map(|entry| Past { when: entry.when(), id: entry.id, old: entry.old, new: entry.new, losses: entry.losses });
        let mut all: Vec<_> = done.chain(named).collect();
        all.sort_by_key(|past| std::cmp::Reverse(past.when));
        Ok(all)
    }

    /// Gives a file another name in its folder, with a number when that is taken. The old one can be brought back.
    pub fn rename(&self, file: &Path, name: &str) -> io::Result<PathBuf> {
        let folder = file.parent().ok_or(io::ErrorKind::NotFound)?;
        let (stem, ending) = name.rsplit_once('.').map_or((name, None), |(stem, ending)| (stem, Some(ending)));
        let stem = allowed(stem);
        if stem.is_empty() {
            return Err(io::ErrorKind::InvalidFilename.into());
        }
        let wanted = folder.join(ending.map_or_else(|| stem.clone(), |ending| format!("{stem}.{ending}")));
        let new = match ending {
            Some(ending) if plain(&wanted) != plain(file) => free_file(folder, &stem, ending),
            _ => wanted,
        };
        move_to(file, &new)?;
        let old = self.renames.take(file).map_or_else(|| file.to_owned(), |before| before.old);
        if old != new {
            self.renames.add(&old, &new);
        }
        Ok(new)
    }

    /// The newest first. A file that somebody made something else of meanwhile is none of them.
    pub fn slips(&self) -> Vec<Slip> {
        let meant = |file: &Path| -> Vec<_> {
            let kind = Kind::of(file).ok().flatten();
            let ending = file.extension().unwrap_or_default().to_string_lossy().into_owned();
            kind.into_iter().flat_map(|kind| meant(kind, &ending)).map(|kind| kind.endings()[0]).collect()
        };
        let all = self.slips.all().into_iter();
        all.map(|slip| Slip { meant: meant(&slip.new), old: slip.old, new: slip.new, when: slip.when })
            .filter(|slip| !slip.meant.is_empty())
            .collect()
    }

    /// Gives the file with a slip the ending that was meant and makes it what that says; without one it gets its old name.
    pub fn mend(&self, file: &Path, ending: Option<&str>) -> Result<(), String> {
        let _mending = self.mending.lock().unwrap_or_else(PoisonError::into_inner);
        let slip = self.slips.take(file).ok_or("this file is no longer known")?;
        let named = ending.map_or_else(|| slip.old.clone(), |ending| slip.new.with_extension(ending));
        let kinds = Kind::of(&slip.new).map(|from| from.zip(ending.and_then(Kind::ending)));
        let kinds = match kinds.and_then(|kinds| put(&slip.new, &named).map(|()| kinds)) {
            Ok(kinds) => kinds,
            Err(error) => {
                self.slips.put_back(slip);
                return Err(error.to_string());
            }
        };
        let go_on = |_| if self.is_stopping.load(Ordering::Relaxed) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) };
        match kinds {
            Some((from, to)) if from != to => {
                self.store.change(&slip.old, &named, from, to, &go_on).map(drop).map_err(|error| error.to_string())
            }
            _ => Ok(()),
        }
    }

    /// The name was meant so.
    pub fn leave(&self, file: &Path) {
        self.slips.take(file);
    }

    pub fn undo(&self, id: &str) -> Result<(), String> {
        if let Some(file) = id.strip_prefix(NAMED) {
            let named = self.renames.take(Path::new(file)).ok_or("this change is no longer known")?;
            return move_to(&named.new, &named.old).map_err(|error| {
                self.renames.put_back(named);
                error.to_string()
            });
        }
        let is_it = |entry: &Entry| entry.id == id && entry.made.is_some();
        let entry = self.store.entries().map_err(|error| error.to_string())?.into_iter().find(is_it);
        self.store.undo(&entry.ok_or("this change is no longer known")?).map_err(|error| error.to_string())
    }
}

/// What the id of a change begins with that was only one of the name.
const NAMED: &str = "name:";

/// Never over another file.
fn move_to(file: &Path, new: &Path) -> io::Result<()> {
    // Windows takes a name in other capitals for the same file.
    if plain(file) == plain(new) { fs::rename(file, new) } else { put(file, new) }
}

fn state(clouds: &Clouds, folder: &Path) -> State {
    match clouds.place(folder) {
        Place::Cloud => State::Cloud,
        Place::Network => State::Network,
        Place::Here if fs::read_dir(folder).is_ok() => State::Fine,
        Place::Here => State::Gone,
    }
}

/// A folder inside another one is watched with it, so it must not be watched twice.
fn outermost(folders: Vec<PathBuf>) -> Vec<PathBuf> {
    let plain = |folder: &PathBuf| PathBuf::from(folder.to_string_lossy().to_lowercase());
    let mut kept: Vec<PathBuf> = Vec::new();
    for folder in folders {
        if kept.iter().any(|other| plain(&folder).starts_with(plain(other))) {
            continue;
        }
        kept.retain(|other| !plain(other).starts_with(plain(&folder)));
        kept.push(folder);
    }
    kept
}

#[cfg(test)]
mod tests {
    use shell::keeper::SENSES;

    use super::*;

    #[test]
    fn no_folder_is_watched_twice() {
        let folders = ["C:/a/b", "D:/x", "c:/A", "C:/a/c/d", "C:/ab", "D:/x"].map(PathBuf::from).to_vec();
        assert_eq!(outermost(folders), ["D:/x", "c:/A", "C:/ab"].map(PathBuf::from));
    }

    #[test]
    fn a_slip_is_mended_or_gets_its_old_name_back() {
        let folder = std::env::temp_dir().join(format!("converthing-mend-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let [old, slip, right] = ["a.png", "a.kpg", "a.pgn"].map(|name| folder.join(name));
        let keeping =
            Keeping::open(&folder.join("own"), folder.join("own/originals"), Vec::new(), SENSES, Arc::new(|_| ())).unwrap();
        let known = || keeping.slips().into_iter().map(|slip| slip.meant).collect::<Vec<_>>();
        let png = b"\x89PNG\r\n\x1A\n and no more";
        fs::write(&slip, png).unwrap();
        keeping.slips.add(&old, &slip);
        assert_eq!(known(), [["jpg"]]);
        // Another file has the name: nothing is touched.
        fs::write(&old, "of somebody").unwrap();
        assert!(keeping.mend(&slip, None).is_err());
        assert_eq!((known().len(), fs::read(&old).unwrap()), (1, b"of somebody".to_vec()));
        fs::remove_file(&old).unwrap();
        // Damaged, it cannot become a JPG and has its old name again.
        assert!(keeping.mend(&slip, Some("jpg")).is_err());
        assert_eq!((known().len(), fs::read(&old).unwrap()), (0, png.to_vec()));
        fs::rename(&old, &right).unwrap();
        keeping.slips.add(&old, &right);
        assert_eq!(known(), [["png"]]);
        keeping.mend(&right, Some("png")).unwrap();
        assert_eq!(fs::read(&old).unwrap(), png);
        assert!(!right.exists() && known().is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_name_comes_back_from_the_history() {
        let folder = std::env::temp_dir().join(format!("converthing-rename-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let at = |name: &str| folder.join(name);
        let open = || Keeping::open(&at("own"), at("own/originals"), Vec::new(), SENSES, Arc::new(|_| ())).unwrap();
        fs::write(at("scan.pdf"), "one").unwrap();
        fs::write(at("Bill.pdf"), "other").unwrap();
        let keeping = open();
        assert_eq!(keeping.rename(&at("scan.pdf"), "bill: .pdf").unwrap(), at("bill (2).pdf"));
        assert_eq!(keeping.rename(&at("bill (2).pdf"), "Letter.pdf").unwrap(), at("Letter.pdf"));
        assert_eq!(keeping.rename(&at("Letter.pdf"), "letter.pdf").unwrap(), at("letter.pdf"));
        assert!(keeping.rename(&at("letter.pdf"), " .pdf").is_err() && keeping.rename(&at("gone.pdf"), "a.pdf").is_err());
        let past = open().past().unwrap();
        assert_eq!(
            past.iter().map(|one| (one.old.clone(), one.new.clone())).collect::<Vec<_>>(),
            [(at("scan.pdf"), at("letter.pdf"))]
        );
        fs::write(at("scan.pdf"), "of somebody").unwrap();
        assert!(keeping.undo(&past[0].id).is_err() && keeping.past().unwrap().len() == 1);
        fs::remove_file(at("scan.pdf")).unwrap();
        keeping.undo(&past[0].id).unwrap();
        assert_eq!((fs::read(at("scan.pdf")).unwrap(), fs::read(at("Bill.pdf")).unwrap()), (b"one".to_vec(), b"other".to_vec()));
        assert!(keeping.past().unwrap().is_empty() && !at("a.pdf").exists());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_that_may_not_be_read_stops_nothing() {
        let folder = std::env::temp_dir().join(format!("converthing-locked-{}", std::process::id()));
        let [locked, free] = ["locked", "free"].map(|name| folder.join(name));
        [&locked, &free].into_iter().for_each(|folder| fs::create_dir_all(folder).unwrap());
        let everyone_may = |rights: [&str; 2]| {
            assert!(std::process::Command::new("icacls").arg(&locked).args(rights).output().unwrap().status.success());
        };
        everyone_may(["/deny", "*S-1-1-0:(RD)"]);
        let open =
            || Keeping::open(&folder.join("own"), folder.join("own/originals"), Vec::new(), SENSES, Arc::new(|_| ())).unwrap();
        let wanted = Settings { watches: true, folders: vec![locked.clone(), free.clone()], ..Settings::default() };
        let shown = open().change(wanted).unwrap();
        assert_eq!(shown.folders.iter().map(|folder| folder.state).collect::<Vec<_>>(), [State::Gone, State::Fine]);
        assert!(open().watches());
        everyone_may(["/remove:d", "*S-1-1-0"]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn settings_come_back_and_a_folder_that_is_gone_stops_nothing() {
        let folder = std::env::temp_dir().join(format!("converthing-settings-{}", std::process::id()));
        fs::create_dir_all(folder.join("here")).unwrap();
        let open = || {
            Keeping::open(&folder.join("own"), folder.join("own/originals"), vec![folder.join("here")], SENSES, Arc::new(|_| ()))
                .unwrap()
        };
        assert!(!open().watches());
        let wanted = Settings {
            edge: true,
            watches: true,
            folders: vec![folder.join("gone"), folder.join("here")],
            language: Some("tr".into()),
            theme: Some(Look::Dark),
            save_in: Some(folder.join("results")),
            untold: vec![Trace::Place, Trace::AiLabel],
            kept_for: Some(30),
        };
        let shown = open().change(wanted.clone()).unwrap();
        assert_eq!(shown.folders.iter().map(|folder| folder.state).collect::<Vec<_>>(), [State::Gone, State::Fine]);
        let again = open();
        assert_eq!(again.now().0, wanted);
        assert!(again.now().1.is_some());
        drop(again);
        fs::write(folder.join("own/settings.json"), "{").unwrap();
        assert!(!open().watches());
        fs::remove_dir_all(folder).unwrap();
    }
}
