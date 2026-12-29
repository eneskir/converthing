//! The page on which files get their names from what is in them.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use converter::naming::{Names, Proposal};
use serde::{Deserialize, Serialize};
use shell::places::is_away;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, State};

use crate::keeping::Keeping;

/// Goes up when files are given or left, which ends the reading of those before.
#[derive(Default)]
pub struct Naming(AtomicUsize);

#[derive(Serialize)]
pub struct Found {
    path: PathBuf,
    /// None when nothing in it is a name.
    proposal: Option<Proposal>,
}

#[derive(Deserialize)]
pub struct Rename {
    path: PathBuf,
    /// With its ending.
    name: String,
}

#[derive(Serialize)]
pub struct Renamed {
    path: PathBuf,
    new: Option<PathBuf>,
    why: Option<String>,
}

#[tauri::command(async)]
pub fn names(naming: State<Naming>, paths: Vec<PathBuf>, news: Channel<Found>) {
    let turn = naming.0.fetch_add(1, Ordering::Relaxed) + 1;
    let mut names = Names::default();
    for path in paths {
        if naming.0.load(Ordering::Relaxed) != turn {
            return;
        }
        // Reading a file that lies in the cloud would fetch it.
        let proposal = if is_away(&path) { None } else { names.propose(&path).ok().flatten() };
        drop(news.send(Found { path, proposal }));
    }
}

#[tauri::command]
pub fn leave_names(naming: State<Naming>) {
    naming.0.fetch_add(1, Ordering::Relaxed);
}

#[tauri::command(async)]
pub fn rename(app: AppHandle, keeping: State<Keeping>, files: Vec<Rename>) -> Vec<Renamed> {
    let one = |Rename { path, name }| match keeping.rename(&path, &name) {
        Ok(new) => Renamed { path, new: Some(new), why: None },
        Err(error) => Renamed { path, new: None, why: Some(error.to_string()) },
    };
    let done = files.into_iter().map(one).collect();
    let _ = app.emit("changed", ());
    done
}
