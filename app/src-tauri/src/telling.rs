//! What a file tells beside what it shows, and what a result shows other than its original.

use std::path::{Path, PathBuf};

use converter::error::{Error, Result};
use converter::form::Area;
use converter::kind::Kind;
use converter::media::{self, Side};
use converter::speech::{self, Care, Voice};
use converter::traces::{self, Group, Trace};
use serde::{Deserialize, Serialize};
use tauri::ipc::Response;

use crate::{Told, words};

/// One thing that a file tells.
#[derive(Serialize)]
pub struct One {
    trace: Trace,
    group: Group,
    /// For a person to read.
    value: String,
}

/// All that a file tells. Nothing where none of it can be taken out.
#[tauri::command(async)]
pub fn traces(path: PathBuf) -> Told<Vec<One>> {
    told(&path).map_err(words)
}

fn told(path: &Path) -> Result<Vec<One>> {
    if !Kind::of(path)?.is_some_and(traces::can) {
        return Ok(Vec::new());
    }
    let found = traces::of(path)?.into_iter();
    Ok(found.map(|found| One { trace: found.trace, group: found.trace.group(), value: found.value }).collect())
}

/// Who can read a document out.
#[tauri::command(async)]
pub fn voices() -> Told<Vec<Voice>> {
    speech::voices().map_err(words)
}

/// How carefully speech can be written down with the models that are here.
#[tauri::command(async)]
pub fn cares() -> Vec<Care> {
    Care::ALL.into_iter().filter(|care| care.is_here()).collect()
}

/// How loud a sound is from its beginning to its end, from 0 to 1.
#[tauri::command(async)]
pub fn loudness(path: PathBuf) -> Told<Vec<f32>> {
    media::loudness(&path).map_err(words)
}

#[derive(Deserialize)]
pub struct Pair {
    original: PathBuf,
    result: PathBuf,
    /// The second of the result that is looked at, and the one of the original where the result begins.
    at: f64,
    begins: f64,
    /// Counted from 0.
    page: usize,
    /// The part of the original that became the result.
    area: Option<Area>,
    /// The part of the result that is looked at.
    view: Option<Area>,
    longest: u32,
}

/// Stands before the pictures.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Facts {
    size: (u32, u32),
    most: u8,
    share: f64,
    is_scaled: bool,
    stronger: u8,
    /// How many bytes the original, the result and the difference have.
    lengths: [usize; 3],
}

/// How many bytes the facts have, those as JSON, and the three pictures as WebP.
#[tauri::command(async)]
pub fn compare(pair: Pair) -> Told<Response> {
    compared(&pair).map(Response::new).map_err(words)
}

fn compared(pair: &Pair) -> Result<Vec<u8>> {
    let side = |path, second, area| {
        let kind = Kind::of(path)?.ok_or(Error::Unknown)?;
        Ok::<_, Error>(Side { path, kind, page: pair.page, second, area })
    };
    let original = side(&pair.original, pair.begins + pair.at, pair.area)?;
    let apart = media::apart(original, side(&pair.result, pair.at, None)?, pair.view, pair.longest)?;
    let pictures = [apart.before, apart.after, apart.difference];
    let facts = Facts {
        size: apart.size,
        most: apart.most,
        share: apart.share,
        is_scaled: apart.is_scaled,
        stronger: media::STRONGER,
        lengths: pictures.each_ref().map(Vec::len),
    };
    let facts = serde_json::to_vec(&facts).map_err(|_| Error::Broken)?;
    Ok([&(facts.len() as u32).to_le_bytes()[..], &facts, &pictures.concat()].concat())
}

/// Whether both have a picture that can be laid on the other.
pub fn can_compare(original: &Path, result: &Path) -> bool {
    let can = |path| Kind::of(path).ok().flatten().is_some_and(media::can_compare);
    result.is_file() && can(original) && can(result)
}
