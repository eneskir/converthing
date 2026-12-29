//! The page of a scan: what is read on its pages, for somebody who looks the words over.

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use converter::scanned::{self, Seen};
use tauri::State;
use tauri::ipc::Channel;

use crate::desk::Why;

/// Goes up when a scan is opened or left, which ends the reading of the one before.
#[derive(Default)]
pub struct Scanning(AtomicUsize);

#[tauri::command(async)]
pub fn read_scan(turn: State<Scanning>, path: PathBuf, language: Option<String>, news: Channel<f32>) -> Result<Seen, Why> {
    let own = turn.0.fetch_add(1, Ordering::Relaxed) + 1;
    let progress = |done: f32| {
        drop(news.send(done));
        if turn.0.load(Ordering::Relaxed) == own { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
    };
    scanned::read(&path, language.as_deref(), &progress).map_err(|error| Why::of(&error))
}

#[tauri::command(async)]
pub fn leave_scan(turn: State<Scanning>) {
    turn.0.fetch_add(1, Ordering::Relaxed);
}
