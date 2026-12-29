//! Work that was asked for without the window, and what its small window, the card, tells of it. It has a desk of its
//! own, so that closing the large window does not end it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use converter::document::Loss;
use converter::pasted::Copied;
use serde::Serialize;

use crate::desk::{Asked, Desk, News, Why, names};
use crate::start::{Paste, Wish};

#[derive(Default)]
pub struct Errands {
    desk: Desk,
    /// How many were taken on and are not over.
    open: AtomicUsize,
    /// The number of the newest one, and up to which they were stopped.
    newest: AtomicU64,
    stopped: AtomicU64,
    /// One after the other.
    turn: Mutex<()>,
    card: Mutex<Card>,
}

/// Files to be made the same of.
pub struct Errand {
    number: u64,
    pub files: Vec<PathBuf>,
    pub wish: Wish,
    /// What the files are made of, when somebody copied it.
    copied: Option<(Copied, Paste)>,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub is_working: bool,
    all: usize,
    done: usize,
    /// Of all files together, from 0 to 1.
    share: f32,
    /// The file that is under way.
    now: Option<PathBuf>,
    #[serde(serialize_with = "count")]
    pub made: Vec<PathBuf>,
    failed: Vec<Failed>,
    changed: Vec<Changed>,
    light: Light,
    /// Files that got a wrong ending while the large window was closed.
    #[serde(skip)]
    pub slips: Vec<PathBuf>,
    #[serde(skip)]
    under_way: HashMap<PathBuf, f32>,
}

#[derive(Clone, Serialize)]
struct Failed {
    path: PathBuf,
    why: Why,
    /// Nothing when trying again would end the same way.
    #[serde(serialize_with = "whether")]
    again: Option<Wish>,
}

fn whether<S: serde::Serializer>(again: &Option<Wish>, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_bool(again.is_some())
}

fn count<S: serde::Serializer>(made: &[PathBuf], to: S) -> Result<S::Ok, S::Error> {
    to.serialize_u64(made.len() as u64)
}

/// Files that already weighed no more than was asked, and were left alone.
#[derive(Clone, Default, Serialize)]
struct Light {
    files: Vec<PathBuf>,
    under: u64,
}

/// A result with layers that may look different.
#[derive(Clone, Serialize)]
struct Changed {
    path: PathBuf,
    losses: Vec<Loss>,
}

impl Card {
    /// Whether there is something that somebody should see when the work is over.
    pub fn asks(&self) -> bool {
        // Beside results, files that are left alone need no word.
        let is_nothing_new = self.made.is_empty() && !self.light.files.is_empty();
        is_nothing_new || !self.failed.is_empty() || !self.changed.is_empty() || !self.slips.is_empty()
    }

    fn count(&mut self) {
        let begun: f32 = self.under_way.values().sum();
        self.share = if self.all == 0 { 0.0 } else { (self.done as f32 + begun) / self.all as f32 };
    }

    fn leave_alone(&mut self, files: Vec<PathBuf>, wish: Wish) {
        self.done += files.len();
        self.light.files.extend(files);
        self.light.under = wish.under.unwrap_or(self.light.under);
        self.count();
    }

    fn take(&mut self, path: &Path, news: News, again: Option<Wish>) {
        if let News::Working { done, .. } = news {
            if self.under_way.insert(path.to_owned(), done).is_none() {
                self.now = Some(path.to_owned());
            }
            return self.count();
        }
        self.under_way.remove(path);
        if self.now.as_deref() == Some(path) {
            self.now = self.under_way.keys().next().cloned();
        }
        self.done += 1;
        match news {
            News::Done { output, losses, .. } => {
                self.made.push(output);
                if losses.iter().any(|loss| !loss.layer.is_empty()) {
                    self.changed.push(Changed { path: path.to_owned(), losses });
                }
            }
            News::Failed { why, .. } => {
                let again = again.filter(|_| why.may_pass());
                self.failed.push(Failed { path: path.to_owned(), why, again });
            }
            News::Stopped { .. } | News::Working { .. } => {
                self.done -= 1;
                self.all -= 1;
            }
        }
        self.count();
    }
}

impl Errands {
    pub fn are_open(&self) -> bool {
        self.open.load(Ordering::SeqCst) > 0
    }

    pub fn card(&self) -> MutexGuard<'_, Card> {
        self.card.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts from now on, so that the program does not end before the work begins.
    pub fn take(&self, files: Vec<PathBuf>, wish: Wish) -> Errand {
        let mut card = self.card();
        self.open.fetch_add(1, Ordering::SeqCst);
        card.is_working = true;
        card.all += files.len();
        card.count();
        Errand { number: self.newest.fetch_add(1, Ordering::SeqCst) + 1, files, wish, copied: None }
    }

    pub fn take_copied(&self, copied: Copied, paste: Paste) -> Errand {
        let wish = Wish { to: Some(paste.to), under: None };
        let files = copied.sources(names(&paste));
        Errand { copied: Some((copied, paste)), ..self.take(files, wish) }
    }

    /// Takes on once more what may pass now.
    pub fn take_again(&self) -> Vec<Errand> {
        let mut again: Vec<(Wish, Vec<PathBuf>)> = Vec::new();
        let mut card = self.card();
        for failed in std::mem::take(&mut card.failed) {
            let Some(wish) = failed.again else {
                card.failed.push(failed);
                continue;
            };
            card.all -= 1;
            card.done -= 1;
            match again.iter_mut().find(|(other, _)| *other == wish) {
                Some((_, files)) => files.push(failed.path),
                None => again.push((wish, vec![failed.path])),
            }
        }
        drop(card);
        again.into_iter().map(|(wish, files)| self.take(files, wish)).collect()
    }

    /// `tell` is called whenever the card says something new.
    pub fn run(&self, errand: Errand, folder: Option<PathBuf>, tell: &(impl Fn() + Sync)) {
        let Errand { number, files, wish, copied } = errand;
        let turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let is_stopped = number <= self.stopped.load(Ordering::SeqCst);
        let (light, files): (Vec<_>, Vec<_>) = files.into_iter().partition(|file| !is_stopped && wish.is_met_by(file));
        self.card().leave_alone(light, wish);
        let hear = |news: News| {
            let place = news.place();
            // Something else may be copied by then.
            self.card().take(&files[place], news, Some(wish).filter(|_| copied.is_none()));
            tell();
        };
        if is_stopped {
            (0..files.len()).for_each(|place| hear(News::Stopped { place }));
        } else if let Some((copied, paste)) = &copied {
            self.desk.paste(copied, paste, &hear);
        } else {
            self.desk.convert(&Asked::alike(&files, wish, folder), &hear);
        }
        drop(turn);
        let mut card = self.card();
        card.is_working = self.open.fetch_sub(1, Ordering::SeqCst) > 1;
        drop(card);
        tell();
    }

    pub fn stop(&self) {
        self.stopped.store(self.newest.load(Ordering::SeqCst), Ordering::SeqCst);
        self.desk.stop();
    }

    /// Returns when none is open any more. One that began in this moment is stopped too.
    pub fn stop_and_wait(&self) {
        while self.are_open() {
            self.stop();
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// A file that was to become something else by its new name, and has its old one again.
    pub fn given_back(&self, path: PathBuf, why: Why) {
        self.card().failed.push(Failed { path, why, again: None });
    }

    /// Forgets what is over. What is under way goes on.
    pub fn forget(&self) {
        let mut card = self.card();
        let old = std::mem::take(&mut *card);
        let Card { is_working, all, done, now, under_way, .. } = old;
        *card = Card { is_working, all: all - done, now, under_way, ..Card::default() };
        card.count();
    }

    /// The file is dealt with elsewhere.
    pub fn leave(&self, path: &Path) {
        self.card().changed.retain(|changed| changed.path != path);
    }
}

#[cfg(test)]
mod tests {
    use converter::kind::Kind;

    use super::*;

    const WISH: Wish = Wish { to: Some(Kind::Jpeg), under: None };

    fn seen(errands: &Errands) -> Card {
        errands.card().clone()
    }

    #[test]
    fn what_fails_is_told_and_only_what_may_pass_is_tried_again() {
        let folder = std::env::temp_dir().join(format!("converthing-errands-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (broken, gone) = (folder.join("broken.png"), folder.join("gone.png"));
        std::fs::write(&broken, b"\x89PNG\r\n\x1a\n").unwrap();
        let errands = Errands::default();
        let errand = errands.take(vec![broken.clone(), gone.clone()], WISH);
        assert!(errands.are_open() && seen(&errands).is_working && !seen(&errands).asks());
        errands.run(errand, None, &|| ());
        assert!(!errands.are_open() && !seen(&errands).is_working && seen(&errands).asks());
        let told = serde_json::to_value(&*errands.card()).unwrap();
        assert_eq!((told["all"].as_u64(), told["done"].as_u64(), told["share"].as_f64()), (Some(2), Some(2), Some(1.0)));
        let again = errands.take_again();
        assert_eq!(again.iter().flat_map(|errand| &errand.files).collect::<Vec<_>>(), [&gone]);
        let failed = seen(&errands).failed;
        assert_eq!(failed.iter().map(|failed| &failed.path).collect::<Vec<_>>(), [&broken]);
        again.into_iter().for_each(|errand| errands.run(errand, None, &|| ()));
        assert_eq!((seen(&errands).all, seen(&errands).done, seen(&errands).failed.len()), (2, 2, 2));
        errands.forget();
        assert_eq!((seen(&errands).all, seen(&errands).asks()), (0, false));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_was_copied_becomes_files_in_the_folder() {
        let folder = std::env::temp_dir().join(format!("converthing-copied-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let paste = |to| Paste { to, folder: folder.clone(), named: "Yazı".into() };
        let errands = Errands::default();
        errands.run(errands.take_copied(Copied::Words("ışık".into()), paste(Kind::Txt)), None, &|| ());
        assert_eq!(std::fs::read_to_string(folder.join("Yazı.txt")).unwrap(), "ışık");
        assert!(!errands.are_open() && !seen(&errands).asks() && seen(&errands).made == [folder.join("Yazı.txt")]);
        let gone = Copied::Files(vec![folder.join("gone.png"), folder.join("Yazı.txt")]);
        errands.run(errands.take_copied(gone, paste(Kind::Mp3)), None, &|| ());
        assert_eq!((seen(&errands).failed.len(), errands.take_again().len()), (2, 0));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_that_is_small_already_is_left_alone() {
        let folder = std::env::temp_dir().join(format!("converthing-light-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (light, heavy) = (folder.join("light.jpg"), folder.join("heavy.jpg"));
        std::fs::write(&light, [0; 100]).unwrap();
        std::fs::write(&heavy, [0; 101]).unwrap();
        let errands = Errands::default();
        let under = Wish { to: None, under: Some(100) };
        errands.run(errands.take(vec![light.clone()], under), None, &|| ());
        let told = serde_json::to_value(seen(&errands)).unwrap();
        assert_eq!((told["done"].as_u64(), &told["light"]), (Some(1), &serde_json::json!({ "files": [light], "under": 100 })));
        assert!(seen(&errands).asks() && seen(&errands).failed.is_empty());
        errands.card().made.push(folder.join("made.jpg"));
        assert!(!seen(&errands).asks());
        errands.run(errands.take(vec![heavy, light.clone()], under), None, &|| ());
        assert_eq!((seen(&errands).failed.len(), seen(&errands).light.files.len(), seen(&errands).done), (1, 2, 3));
        errands.run(errands.take(vec![light], Wish { to: Some(Kind::Png), under: Some(100) }), None, &|| ());
        assert_eq!((seen(&errands).failed.len(), seen(&errands).light.files.len()), (2, 2));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_stop_ends_what_waits_and_not_what_comes_later() {
        let errands = Errands::default();
        let waiting = errands.take(vec!["a.png".into(), "b.png".into()], WISH);
        errands.stop();
        let later = errands.take(vec!["c.png".into()], WISH);
        errands.run(waiting, None, &|| ());
        assert_eq!((seen(&errands).all, seen(&errands).failed.len(), errands.are_open()), (1, 0, true));
        errands.run(later, None, &|| ());
        assert_eq!((seen(&errands).all, seen(&errands).failed.len(), errands.are_open()), (1, 1, false));
    }
}
