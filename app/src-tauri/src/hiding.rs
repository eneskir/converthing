//! The page on which text is blacked out: a file is read once, and searched as often as somebody types.

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use converter::hiding::{Mark, Place, Reading};
use serde::{Deserialize, Serialize};
use tauri::State;
use tauri::ipc::Channel;

use crate::desk::{Desk, News, Why};

#[derive(Default)]
pub struct Hiding {
    /// Goes up when a file is opened or left, which ends the reading of the one before.
    turn: AtomicUsize,
    read: Mutex<Option<(PathBuf, Arc<Reading>)>>,
}

impl Hiding {
    fn keep(&self, read: Option<(PathBuf, Arc<Reading>)>) {
        *self.read.lock().unwrap_or_else(PoisonError::into_inner) = read;
    }
}

#[derive(Serialize)]
pub struct Found {
    pages: usize,
    marks: Vec<Mark>,
}

#[derive(Deserialize)]
pub struct Hidden {
    path: PathBuf,
    places: Vec<Place>,
    /// Without its ending.
    name: String,
    folder: Option<PathBuf>,
}

/// Reads a file and tells what in it looks like it belongs to a person.
#[tauri::command(async)]
pub fn find_private(hiding: State<Hiding>, path: PathBuf, news: Channel<f32>) -> Result<Found, Why> {
    let turn = hiding.turn.fetch_add(1, Ordering::Relaxed) + 1;
    hiding.keep(None);
    let is_left = || hiding.turn.load(Ordering::Relaxed) != turn;
    let progress = |done: f32| {
        drop(news.send(done));
        if is_left() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    };
    let reading = Reading::of(&path, &progress).map_err(|error| Why::of(&error))?;
    let found = Found { pages: reading.pages(), marks: reading.marks(&[]) };
    if !is_left() {
        hiding.keep(Some((path, Arc::new(reading))));
    }
    Ok(found)
}

/// Where these words stand. Nowhere while the file is not read.
#[tauri::command(async)]
pub fn find_words(hiding: State<Hiding>, path: PathBuf, words: String) -> Vec<Mark> {
    let read = hiding.read.lock().unwrap_or_else(PoisonError::into_inner);
    let reading = read.as_ref().filter(|(of, _)| *of == path).map(|(_, reading)| reading.clone());
    drop(read);
    reading.map(|reading| reading.words(&[words])).unwrap_or_default()
}

/// Nothing of the file stays in memory once its page is closed.
#[tauri::command(async)]
pub fn leave_private(hiding: State<Hiding>) {
    hiding.turn.fetch_add(1, Ordering::Relaxed);
    hiding.keep(None);
}

#[tauri::command(async)]
pub fn hide(desk: State<Desk>, asked: Hidden, news: Channel<News>) -> News {
    let Hidden { path, places, name, folder } = asked;
    desk.hide(&path, &places, &name, folder.as_deref(), &|told| drop(news.send(told)))
}
