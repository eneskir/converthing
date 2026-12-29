//! Watches folders and changes the files that got a new ending by hand.

use std::collections::VecDeque;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use converter::kind::Kind;

use crate::decide::{Decision, Signals, Why, decide};
use crate::places::{Clouds, Place};
use crate::slips::Slips;
use crate::store::{Entry, Error, Store, is_in_workshop};
use crate::windows::{self, Bell, Folder, Heard, Name};

/// What happens, for the window and the list of changes.
#[derive(Debug)]
pub enum News {
    Begun {
        old: PathBuf,
        new: PathBuf,
    },
    Progress {
        new: PathBuf,
        done: f32,
    },
    Converted(Entry),
    TakenBack(Entry),
    /// The file has its old name back and is what it was.
    GivenBack {
        old: PathBuf,
        why: Error,
    },
    LeftAlone {
        new: PathBuf,
        why: Option<Why>,
    },
    /// The new ending is a slip of the hand. The file is left as it is.
    Slipped {
        old: PathBuf,
        new: PathBuf,
    },
    /// The file with this slip got another name.
    Renamed {
        slip: PathBuf,
    },
    /// Too many files changed at once to see each of them.
    Missed,
    /// This folder is no longer there.
    FolderGone(PathBuf),
}

pub type Tell = Arc<dyn Fn(News) + Send + Sync>;

/// Works until it is dropped. A conversion that is under way then stops, and its file gets its old name back.
pub struct Keeper {
    stopping: Arc<AtomicBool>,
    end: Arc<Bell>,
    threads: Vec<JoinHandle<()>>,
}

struct Rename {
    old: PathBuf,
    new: PathBuf,
    signals: Signals,
}

struct Event {
    at: Instant,
    /// `None`: some were missed.
    rename: Option<Rename>,
}

enum Task {
    Convert { rename: Rename, from: Kind, to: Kind },
    TakeBack(Entry),
}

/// Who works at the computer when a file gets its new name.
pub type Senses = fn() -> Signals;

pub const SENSES: Senses = windows::signals;
/// Takes every change of a name for one by hand, so that a script can stand in for somebody.
pub const ANY_HAND: Senses = || Signals { explorer_in_front: true, since_input_ms: 0, renames_lately: 1 };

/// So many files are changed at the same time.
const HANDS: usize = 3;

impl Keeper {
    /// Refuses folders that are kept in step with a cloud or lie on another computer.
    pub fn start(store: Arc<Store>, slips: Arc<Slips>, folders: Vec<PathBuf>, senses: Senses, tell: Tell) -> io::Result<Self> {
        let clouds = Clouds::of_this_computer();
        let (send, events) = channel();
        let end = Arc::new(Bell::new()?);
        let mut opened = Vec::new();
        for path in folders {
            if clouds.place(&path) != Place::Here {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("{} is not only on this computer", path.display()),
                ));
            }
            match Folder::open(&path, end.clone()) {
                Ok(folder) => opened.push((folder, path)),
                // One folder that cannot be read does not stop the others.
                Err(_) => tell(News::FolderGone(path)),
            }
        }
        let mut keeper = Self { stopping: Arc::default(), end, threads: Vec::new() };
        for (folder, path) in opened {
            let (send, tell, stopping) = (send.clone(), tell.clone(), keeper.stopping.clone());
            keeper.threads.push(thread::Builder::new().spawn(move || {
                if listen(folder, &path, senses, &send).is_err() && !stopping.load(Ordering::Relaxed) {
                    tell(News::FolderGone(path));
                }
            })?);
        }
        let (give, tasks) = channel();
        let tasks = Arc::new(Mutex::new(tasks));
        for _ in 0..HANDS {
            let (store, tell, stopping, tasks) = (store.clone(), tell.clone(), keeper.stopping.clone(), tasks.clone());
            keeper.threads.push(thread::Builder::new().spawn(move || work(&store, &tasks, &stopping, &tell))?);
        }
        keeper.threads.push(thread::Builder::new().spawn(move || sort(&store, &slips, &events, &clouds, &give, &tell))?);
        Ok(keeper)
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Relaxed);
        self.end.ring();
        self.threads.drain(..).for_each(|thread| drop(thread.join()));
    }
}

fn listen(mut folder: Folder, path: &Path, senses: Senses, send: &Sender<Event>) -> io::Result<()> {
    let mut before = None;
    loop {
        let heard = folder.listen()?;
        let (at, signals) = (Instant::now(), senses());
        let say = |rename| send.send(Event { at, rename }).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe));
        let Heard::Names(names) = heard else {
            before = None;
            say(None)?;
            continue;
        };
        for name in names {
            match name {
                Name::Old(name) => before = Some(name),
                Name::New(name) => {
                    // The converter names its own results too. They must not look like a crowd.
                    if let Some(old) = before.take().filter(|_| !is_in_workshop(Path::new(&name))) {
                        say(Some(Rename { old: path.join(old), new: path.join(name), signals }))?;
                    }
                }
            }
        }
    }
}

/// Counts the renames that come together, over a while: a slow computer breaks a crowd into several waves.
#[derive(Default)]
struct Crowd(VecDeque<(Instant, usize)>);

impl Crowd {
    const MEMORY: Duration = Duration::from_secs(10);

    fn grows(&mut self, at: Instant, more: usize) -> usize {
        while self.0.front().is_some_and(|(then, _)| at.saturating_duration_since(*then) >= Self::MEMORY) {
            self.0.pop_front();
        }
        self.0.push_back((at, more));
        self.0.iter().map(|(_, count)| count).sum()
    }
}

/// Renames that follow each other closer than this are one wave.
const QUIET: Duration = Duration::from_millis(300);

/// The next renames that came together. The first one of the wave after them stays in `left`.
fn wave(events: &Receiver<Event>, left: &mut Option<Event>) -> Option<Vec<Event>> {
    let first = left.take().or_else(|| events.recv().ok())?;
    let mut last = first.at;
    let mut wave = vec![first];
    while let Ok(next) = events.recv_timeout(QUIET.saturating_sub(last.elapsed())) {
        if next.at.saturating_duration_since(last) > QUIET {
            *left = Some(next);
            break;
        }
        last = next.at;
        wave.push(next);
    }
    Some(wave)
}

fn sort(store: &Store, slips: &Slips, events: &Receiver<Event>, clouds: &Clouds, give: &Sender<Task>, tell: &Tell) {
    /// What was missed was a crowd in any case.
    const MISSED: usize = 1000;
    let mut left = None;
    let mut crowd = Crowd::default();
    while let Some(wave) = wave(events, &mut left) {
        let missed = wave.iter().filter(|event| event.rename.is_none()).count();
        if missed > 0 {
            tell(News::Missed);
        }
        let at = wave.last().map_or_else(Instant::now, |event| event.at);
        let renames_lately = crowd.grows(at, wave.len() + missed * MISSED);
        for mut rename in wave.into_iter().filter_map(|event| event.rename) {
            // Who mends a slip means the same as with a right ending at once.
            if let Some(slip) = slips.take(&rename.old) {
                tell(News::Renamed { slip: slip.new });
                rename.old = slip.old;
            }
            let signals = Signals { renames_lately, ..rename.signals };
            let decision = decide(&rename.old, &rename.new, signals, || match clouds.place(&rename.new) {
                Place::Here => Kind::of(&rename.new).unwrap_or(None).ok_or(Why::ContentUnclear),
                Place::Network | Place::Cloud => Err(Why::Elsewhere),
            });
            let may_turn_back = matches!(decision, Decision::Convert { .. } | Decision::Ignore(Why::NoRoute));
            let entry = may_turn_back.then(|| store.turned_back(&rename.old, &rename.new)).flatten();
            let task = match (entry, decision) {
                (Some(entry), _) => Task::TakeBack(entry),
                (None, Decision::Convert { from, to }) => Task::Convert { rename, from, to },
                (None, Decision::AlreadyRight) => {
                    tell(News::LeftAlone { new: rename.new, why: None });
                    continue;
                }
                (None, Decision::Slip) => {
                    slips.add(&rename.old, &rename.new);
                    tell(News::Slipped { old: rename.old, new: rename.new });
                    continue;
                }
                (None, Decision::Ignore(why)) => {
                    tell(News::LeftAlone { new: rename.new, why: Some(why) });
                    continue;
                }
            };
            if give.send(task).is_err() {
                return;
            }
        }
    }
}

fn work(store: &Store, tasks: &Mutex<Receiver<Task>>, stopping: &AtomicBool, tell: &Tell) {
    loop {
        let task = tasks.lock().unwrap_or_else(PoisonError::into_inner).recv();
        match task {
            Err(_) => return,
            Ok(Task::TakeBack(entry)) => match store.take_back(&entry) {
                Ok(()) => tell(News::TakenBack(entry)),
                Err(why) => tell(News::GivenBack { old: entry.old, why }),
            },
            Ok(Task::Convert { rename: Rename { old, new, .. }, from, to }) => {
                tell(News::Begun { old: old.clone(), new: new.clone() });
                let progress = |done: f32| {
                    tell(News::Progress { new: new.clone(), done });
                    if stopping.load(Ordering::Relaxed) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
                };
                match store.change(&old, &new, from, to, &progress) {
                    Ok(entry) => tell(News::Converted(entry)),
                    Err(why) => tell(News::GivenBack { old, why }),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crowd_is_remembered_for_a_while() {
        let mut crowd = Crowd::default();
        let begin = Instant::now();
        assert_eq!(crowd.grows(begin, 15), 15);
        assert_eq!(crowd.grows(begin + Duration::from_secs(5), 15), 30);
        assert_eq!(crowd.grows(begin + Duration::from_secs(12), 1), 16);
        assert_eq!(crowd.grows(begin + Duration::from_secs(30), 1), 1);
    }

    #[test]
    fn a_wave_ends_with_a_pause() {
        let (send, events) = channel();
        let begin = Instant::now() - Duration::from_secs(5);
        for ms in [0, 100, 350, 900, 1000] {
            send.send(Event { at: begin + Duration::from_millis(ms), rename: None }).unwrap();
        }
        drop(send);
        let mut left = None;
        let sizes: Vec<_> = std::iter::from_fn(|| wave(&events, &mut left)).map(|wave| wave.len()).collect();
        assert_eq!(sizes, [3, 2]);
    }
}
