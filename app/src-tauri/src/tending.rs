//! Converts the new files of chosen folders by themselves, as long as the program runs.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::ops::ControlFlow;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use converter::error::{Error, Result};
use converter::kind::Kind;
use converter::rules::{self, Kinds};
use converter::traces::Trace;
use serde::{Deserialize, Serialize};

const MEMORY: &str = "folders-memory.json";
/// How often the folders are looked at.
const PAUSE: Duration = Duration::from_secs(3);
/// A folder on another computer may not answer, and the program is to end all the same.
const PATIENCE: Duration = Duration::from_secs(5);

/// What happens to the new files of one folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    id: u32,
    folder: PathBuf,
    kinds: Vec<String>,
    /// None until it was chosen.
    to: Option<String>,
    under: Option<u64>,
    untold: Vec<Trace>,
    /// None: in the same folder.
    save_in: Option<PathBuf>,
    is_named: bool,
    is_on: bool,
}

impl Rule {
    fn is_ready(&self) -> bool {
        let is_known = |ending: &String| Kind::ending(ending).is_some();
        !self.kinds.is_empty() && self.kinds.iter().all(is_known) && self.to.as_ref().is_some_and(is_known)
    }

    fn told(&self) -> Option<rules::Rule> {
        let to = self.to.clone().filter(|_| self.is_ready())?;
        Some(rules::Rule {
            id: Some(self.id.to_string()),
            folder: self.folder.clone(),
            kinds: self.kinds.clone(),
            to,
            output: self.save_in.clone().unwrap_or_else(|| self.folder.clone()),
            under: self.under.map(|bytes| format!("{} KB", bytes as f64 / 1000.0)),
            remove: self.untold.iter().map(|trace| trace.name().to_owned()).collect(),
            name: self.is_named,
            enabled: self.is_on,
        })
    }

    /// Whether other files are meant than before, so that those that are there now are none of the new ones.
    fn means_others_than(&self, before: &Self) -> bool {
        let what =
            |rule: &Self| (rule.folder.clone(), rule.kinds.clone(), rule.to.clone(), rule.under, rule.untold.clone(), rule.is_on);
        what(self) != what(before)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    id: u32,
    made: usize,
    /// Names of files that could not be converted.
    failed: Vec<String>,
    /// So many files were there before the rule.
    here: usize,
    is_working: bool,
    is_gone: bool,
}

#[derive(Serialize)]
pub struct Folders {
    rules: Vec<Rule>,
    states: Vec<State>,
}

#[derive(Default)]
struct Now {
    rules: Vec<Rule>,
    /// The rule for which the files are converted too that were there before it.
    whole: Option<u32>,
    working: Option<u32>,
    /// Something changed that is no change of a folder.
    is_due: bool,
}

struct Shared {
    folder: PathBuf,
    now: Mutex<Now>,
    wakes: Condvar,
    /// Goes up when the pass that runs is to end.
    turn: AtomicUsize,
    is_over: AtomicBool,
    /// Held as long as somebody reads or writes the folders.
    kinds: Mutex<Kinds>,
    tell: Box<dyn Fn() + Send + Sync>,
}

pub struct Tending(Arc<Shared>);

fn told(rules: &[Rule]) -> rules::Rules {
    rules::Rules { memory: MEMORY.into(), rules: rules.iter().filter_map(Rule::told).collect() }
}

impl Tending {
    /// `folder` is where the program keeps its own files.
    pub fn open(folder: &Path, tell: impl Fn() + Send + Sync + 'static) -> Self {
        let read = fs::read(folder.join("folders.json")).ok();
        let rules = read.and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
        let shared = Arc::new(Shared {
            folder: folder.to_owned(),
            now: Mutex::new(Now { rules, is_due: true, ..Now::default() }),
            wakes: Condvar::new(),
            turn: AtomicUsize::default(),
            is_over: AtomicBool::default(),
            kinds: Mutex::default(),
            tell: Box::new(tell),
        });
        let own = shared.clone();
        thread::spawn(move || own.work());
        Self(shared)
    }

    /// Whether there is a folder for which the program has to run.
    pub fn works(&self) -> bool {
        self.0.now().rules.iter().any(|rule| rule.is_on && rule.is_ready())
    }

    pub fn folders(&self) -> Result<Folders> {
        self.0.folders()
    }

    pub fn change(&self, wanted: Vec<Rule>) -> Result<Folders> {
        let shared = &self.0;
        let mut kinds = shared.alone();
        let before = shared.now().rules.clone();
        let is_new = |rule: &&Rule| before.iter().find(|old| old.id == rule.id).is_none_or(|old| rule.means_others_than(old));
        let ids: Vec<_> = wanted.iter().filter(is_new).map(|rule| rule.id.to_string()).collect();
        let page = shared.folder.join("folders.json");
        let part = page.with_extension("part");
        fs::write(&part, serde_json::to_vec_pretty(&wanted).map_err(io::Error::from)?)?;
        // First what is there is left, so that a stop in between converts nothing that nobody asked for.
        shared.leave(&wanted, &mut kinds, &ids)?;
        fs::rename(part, page)?;
        shared.now().rules = wanted;
        drop(kinds);
        shared.wake(|_| ());
        shared.folders()
    }

    /// Converts for this rule also the files that were there before it.
    pub fn convert_there(&self, id: u32) {
        self.0.wake(|now| now.whole = Some(id));
    }

    /// Leaves alone what the rule that is at work has not converted yet.
    pub fn stop_there(&self) -> Result<()> {
        let shared = &self.0;
        let id = {
            let mut now = shared.now();
            now.whole.take().or(now.working)
        };
        let mut kinds = shared.alone();
        let rules = shared.now().rules.clone();
        let done = shared.leave(&rules, &mut kinds, &id.map(|id| id.to_string()).into_iter().collect::<Vec<_>>());
        drop(kinds);
        shared.wake(|_| ());
        done
    }

    /// Returns when nothing half made is left.
    pub fn stop(&self) {
        self.0.is_over.store(true, Ordering::SeqCst);
        self.0.turn.fetch_add(1, Ordering::SeqCst);
        self.0.wake(|_| ());
        let begun = Instant::now();
        while matches!(self.0.kinds.try_lock(), Err(TryLockError::WouldBlock)) && begun.elapsed() < PATIENCE {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Shared {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the pass that runs, and lets no other begin meanwhile.
    fn alone(&self) -> MutexGuard<'_, Kinds> {
        self.turn.fetch_add(1, Ordering::SeqCst);
        self.kinds.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self, change: impl FnOnce(&mut Now)) {
        let mut now = self.now();
        change(&mut now);
        now.is_due = true;
        self.wakes.notify_all();
    }

    /// A record that cannot be read is put aside: then all that is there now counts as old.
    fn leave(&self, rules: &[Rule], kinds: &mut Kinds, ids: &[String]) -> Result<()> {
        let done = rules::leave(&told(rules), &self.folder, kinds, ids);
        let Err(Error::Io(error)) = &done else { return done };
        if error.kind() != io::ErrorKind::InvalidData {
            return done;
        }
        fs::rename(self.folder.join(MEMORY), self.folder.join(MEMORY).with_extension("damaged"))?;
        let all: Vec<_> = rules.iter().map(|rule| rule.id.to_string()).collect();
        rules::leave(&told(rules), &self.folder, kinds, &all)
    }

    fn folders(&self) -> Result<Folders> {
        let (rules, working) = {
            let now = self.now();
            (now.rules.clone(), now.working)
        };
        let mut found = rules::states(&told(&rules), &self.folder)?;
        let name = |path: PathBuf| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let states = rules.iter().map(|rule| {
            let rules::State { made, failed, left } = found.remove(&rule.id.to_string()).unwrap_or_default();
            State {
                id: rule.id,
                made,
                failed: failed.into_iter().map(name).collect(),
                here: left,
                is_working: working == Some(rule.id),
                is_gone: !rule.folder.is_dir(),
            }
        });
        Ok(Folders { states: states.collect(), rules })
    }

    fn work(&self) {
        let mut before = None;
        let mut waits = false;
        while !self.is_over.load(Ordering::SeqCst) {
            let rules = {
                let now = self.now();
                let is_idle = |now: &mut Now| !now.is_due && !self.is_over.load(Ordering::SeqCst);
                let mut now = if now.rules.iter().any(|rule| rule.is_on && rule.is_ready()) {
                    self.wakes.wait_timeout_while(now, PAUSE, is_idle).unwrap_or_else(PoisonError::into_inner).0
                } else {
                    self.wakes.wait_while(now, is_idle).unwrap_or_else(PoisonError::into_inner)
                };
                if std::mem::take(&mut now.is_due) {
                    before = None;
                }
                now.rules.clone()
            };
            let seen = Some(listing(&rules));
            if seen == before && !waits {
                continue;
            }
            before = seen;
            waits = self.pass();
        }
    }

    /// Whether another one is due soon.
    fn pass(&self) -> bool {
        let mut kinds = self.kinds.lock().unwrap_or_else(PoisonError::into_inner);
        let turn = self.turn.load(Ordering::SeqCst);
        let (rules, whole) = {
            let now = self.now();
            (now.rules.clone(), now.whole)
        };
        let is_broken = || self.turn.load(Ordering::SeqCst) != turn || self.is_over.load(Ordering::SeqCst);
        let step = |id: &str, done: f32| {
            if is_broken() {
                return ControlFlow::Break(());
            }
            if done == 0.0 {
                self.now().working = id.parse().ok();
                (self.tell)();
            }
            ControlFlow::Continue(())
        };
        let id = whole.map(|id| id.to_string());
        let mut done = rules::apply(&told(&rules), &self.folder, &mut kinds, id.as_deref(), &step);
        if let Err(Error::Io(error)) = &done
            && error.kind() == io::ErrorKind::InvalidData
        {
            // Nothing is converted a second time only because nobody knows any more that it was.
            done = self.leave(&rules, &mut kinds, &[]).map(|()| rules::Pass::default());
        }
        let mut now = self.now();
        let was_working = now.working.take().is_some();
        let is_stopped = done.as_ref().is_ok_and(|pass| pass.is_stopped);
        if !is_stopped && now.whole == whole {
            now.whole = None;
        }
        drop((now, kinds));
        if was_working {
            (self.tell)();
        }
        // What went wrong may have passed the next time, and no file would tell that by a change.
        done.inspect_err(|error| eprintln!("{error}")).map_or(true, |pass| pass.waits || pass.is_stopped)
    }
}

/// Is another one as soon as a file comes, goes or changes.
fn listing(rules: &[Rule]) -> u64 {
    let mut all = DefaultHasher::new();
    for rule in rules.iter().filter(|rule| rule.is_on && rule.is_ready()) {
        for entry in fs::read_dir(&rule.folder).into_iter().flatten().flatten() {
            let told = entry.metadata().map(|data| (data.len(), data.last_write_time())).ok();
            (entry.file_name(), told).hash(&mut all);
        }
        rule.id.hash(&mut all);
    }
    all.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn until(is_so: impl Fn() -> bool) -> bool {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(20) {
            if is_so() {
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn a_new_file_is_converted_and_an_old_one_only_when_asked() {
        let home = std::env::temp_dir().join(format!("converthing-tending-{}", std::process::id()));
        let (own, inbox) = (home.join("own"), home.join("inbox"));
        [&own, &inbox].into_iter().for_each(|folder| fs::create_dir_all(folder).unwrap());
        let put = |name: &str| fs::write(inbox.join(name), format!("# {name}\n\nA letter.\n")).unwrap();
        put("old.md");
        let rule = |to: Option<&str>| Rule {
            id: 7,
            folder: inbox.clone(),
            kinds: vec!["md".into()],
            to: to.map(str::to_owned),
            under: None,
            untold: Vec::new(),
            save_in: None,
            is_named: false,
            is_on: true,
        };
        let tending = Tending::open(&own, || ());
        assert!(!tending.works());
        tending.change(vec![rule(None)]).unwrap();
        assert!(!tending.works());
        let told = tending.change(vec![rule(Some("html"))]).unwrap();
        assert_eq!((told.states[0].here, told.states[0].made, tending.works()), (1, 0, true));
        put("new.md");
        assert!(until(|| tending.folders().unwrap().states[0].made == 1));
        assert!(inbox.join("new.html").exists() && !inbox.join("old.html").exists());
        tending.convert_there(7);
        assert!(until(|| inbox.join("old.html").exists() && tending.folders().unwrap().states[0].here == 0));
        tending.stop();
        // What came while the program did not run is new as well.
        put("later.md");
        let again = Tending::open(&own, || ());
        assert!(again.works() && until(|| again.folders().unwrap().states[0].made == 3));
        // A record that is broken converts nothing again.
        again.stop();
        fs::write(own.join(MEMORY), "{").unwrap();
        // Another program holds the record when the next one begins.
        let lock = own.join(MEMORY).with_added_extension("lock");
        fs::write(&lock, "").unwrap();
        let held = lock.clone();
        let hand = thread::spawn(move || {
            thread::sleep(Duration::from_millis(2500));
            fs::remove_file(held).unwrap();
        });
        ["new.html", "old.html", "later.html"].into_iter().for_each(|name| fs::remove_file(inbox.join(name)).unwrap());
        let third = Tending::open(&own, || ());
        assert!(until(|| third.folders().is_ok_and(|told| told.states[0].here == 3)));
        assert!(!inbox.join("new.html").exists());
        third.stop();
        hand.join().unwrap();
        fs::remove_dir_all(home).unwrap();
    }
}
