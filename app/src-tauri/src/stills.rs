//! Pictures out of a video: what the window shows of them, and those that get another size than the video has.

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;
use std::{env, fs, process, thread};

use converter::convert::{self, Goal, Job, Report};
use converter::document::Loss;
use converter::error::{Error, Result, guarded};
use converter::form::Rules;
use converter::kind::Kind;
use converter::media::{self, Film, Frames, Progress, Stretch};
use converter::place::Part;
use serde::Deserialize;
use tauri::ipc::{Channel, Response};

use crate::{Told, words};

/// Which pictures of a video are wanted.
#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "way", rename_all = "camelCase")]
pub enum Stills {
    /// The one at this second, else the best.
    One {
        at: Option<f64>,
    },
    Several {
        every: f64,
    },
    Moving,
    /// `count`: how many pictures it has, if somebody wrote that. `size`: its width, and its height where somebody wrote one.
    Sheet {
        count: Option<usize>,
        size: Option<(u32, Option<u32>)>,
    },
}

/// Whether a video stands still as this kind, unless somebody asks for more.
pub fn can(from: Kind, to: Kind) -> bool {
    media::can_be_still(from, to) && !media::can(from, to)
}

/// Those as which a video goes on moving if somebody asks for it, the most fitting first.
pub fn moving(from: Kind) -> impl Iterator<Item = Kind> {
    [Kind::WebP, Kind::Avif, Kind::Png].into_iter().filter(move |&to| can(from, to) && Frames::Moving.suit(from, to))
}

impl Stills {
    fn frames(self) -> Frames {
        match self {
            Self::One { at: Some(second) } => Frames::At(second),
            Self::One { at: None } => Frames::Best,
            Self::Several { every } => Frames::Every(every),
            Self::Sheet { count, .. } => Frames::Sheet(count),
            Self::Moving => Frames::Moving,
        }
    }

    pub fn can_be_a_folder(self) -> bool {
        matches!(self, Self::Several { .. })
    }
}

/// Writes the pictures into `folder`. The converter makes them as large as the video is; another size comes in a second step.
pub fn convert(stills: Stills, job: &Job, folder: &Path, goal: &Goal, progress: Progress) -> Result<Report> {
    let frames = match stills.frames() {
        // Whoever saw the best one gets that, at once.
        Frames::Best => found(&job.input).map_or(Frames::Best, Frames::At),
        frames => frames,
    };
    let goal = Goal { frames, ..goal.clone() };
    let of_a_sheet = if let Stills::Sheet { size, .. } = stills { size } else { None };
    if goal.form.is_none() && of_a_sheet.is_none() {
        return convert::convert(job, folder, false, &goal, progress);
    }
    guarded(|| {
        fs::create_dir_all(folder)?;
        let span = goal.part.map(|part| media::span(&job.input, part)).transpose()?;
        let film = Film::open(Stretch { path: &job.input, span, sound: None })?;
        let mut report = match (goal.frames, film.count(goal.frames)) {
            (Frames::Every(seconds), count) if count > 1 => several(&film, (seconds, count), job, folder, &goal, progress)?,
            _ => single(&film, &folder.join(&job.name), job, folder, &goal, of_a_sheet, progress)?,
        };
        report.bytes_before = fs::metadata(&job.input)?.len();
        Ok(report)
    })
}

/// One picture, which first lies whole beside `beside`.
fn single(
    film: &Film,
    beside: &Path,
    job: &Job,
    folder: &Path,
    goal: &Goal,
    of_a_sheet: Option<(u32, Option<u32>)>,
    progress: Progress,
) -> Result<Report> {
    const TAKING: f32 = 0.8;
    let whole = Part::of(&beside.with_added_extension("bmp"))?;
    let mut losses = film.write_one(goal.frames, Kind::Bmp, None, &whole.0, &|done| progress(done * TAKING))?;
    let size = || media::measure(&whole.0, Kind::Bmp)?.size.ok_or(Error::Broken);
    let form = match of_a_sheet {
        Some(wanted) => Some(Rules::exactly(None, fitted(size()?, wanted), goal.limit, goal.kind)),
        None => goal.form.clone(),
    };
    let goal = Goal { kind: goal.kind, limit: goal.limit, form, area: goal.area, ..Goal::default() };
    let job = Job { input: whole.0.clone(), name: job.name.clone() };
    let report = convert::convert(&job, folder, false, &goal, &|done| progress(TAKING + done * (1.0 - TAKING)))?;
    losses.extend(report.losses);
    Ok(Report { losses, ..report })
}

/// A sheet stays whole, so it has its own shape in the size that somebody wrote.
fn fitted((width, height): (u32, u32), (wide, high): (u32, Option<u32>)) -> (u32, u32) {
    let across = f64::from(wide) / f64::from(width);
    let scale = high.map_or(across, |high| across.min(f64::from(high) / f64::from(height)));
    let side = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (side(width), side(height))
}

/// One picture every so many seconds, in a folder of their own. All of them together keep to the limit.
fn several(
    film: &Film,
    (seconds, count): (f64, usize),
    job: &Job,
    folder: &Path,
    goal: &Goal,
    progress: Progress,
) -> Result<Report> {
    const HANDS: usize = 4;
    /// Said of a single picture, not of each of many.
    const WHICH: &str = "one picture of the video is there";
    let output = folder.join(&job.name);
    if output.exists() {
        return Err(Error::OutputExists(output.display().to_string()));
    }
    let part = Part::folder(&output)?;
    let share = |limit: Option<u64>| limit.map(|limit| limit / count as u64);
    let mut form = goal.form.clone();
    if let Some(form) = &mut form {
        form.bytes.most = share(form.bytes.most);
    }
    let one = |number: usize| {
        let name = format!("{}-{}", job.name, number + 1);
        let goal = Goal {
            frames: Frames::At(film.begin() + number as f64 * seconds),
            limit: share(goal.limit),
            form: form.clone(),
            ..goal.clone()
        };
        let job = Job { input: job.input.clone(), name };
        let go_on = |_| progress(number as f32 / count as f32);
        single(film, &part.0.join(&job.name), &job, &part.0, &goal, None, &go_on)
    };
    let (next, losses, fault) = (AtomicUsize::new(0), Mutex::new(Vec::<Loss>::new()), Mutex::new(None));
    let is_whole = || fault.lock().unwrap_or_else(PoisonError::into_inner).is_none();
    let work = || {
        while is_whole() {
            let number = next.fetch_add(1, Ordering::Relaxed);
            if number >= count {
                break;
            }
            match one(number) {
                Ok(report) => {
                    let mut all = losses.lock().unwrap_or_else(PoisonError::into_inner);
                    let told = report.losses.into_iter().filter(|loss| !loss.what.starts_with(WHICH));
                    let new: Vec<_> = told.filter(|loss| !all.contains(loss)).collect();
                    all.extend(new);
                }
                Err(error) => *fault.lock().unwrap_or_else(PoisonError::into_inner) = Some(error),
            }
        }
    };
    thread::scope(|scope| (0..HANDS).for_each(|_| drop(scope.spawn(work))));
    if let Some(error) = fault.into_inner().unwrap_or_else(PoisonError::into_inner) {
        return Err(error);
    }
    let bytes_after = part.length()?;
    part.finish(&output, false)?;
    let losses = losses.into_inner().unwrap_or_else(PoisonError::into_inner);
    Ok(Report { output, bytes_before: 0, bytes_after, recovery: None, layers: 0, losses })
}

/// A picture that `make` writes whole, as the window shows it: as WebP, its sides at most `longest`.
fn seen<T>(longest: u32, make: impl FnOnce(&Path) -> Result<T>) -> Result<(T, Vec<u8>)> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let name = format!("converthing-{}-{}.bmp", process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
    let whole = Part::of(&env::temp_dir().join(name))?;
    let made = make(&whole.0)?;
    let picture = media::look(&whole.0, Kind::Bmp, longest)?.picture.ok_or(Error::Broken)?;
    Ok((made, picture))
}

/// Away from the hands that answer the window: many pictures are asked for at once.
async fn apart<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Told<T> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(words)?.map_err(words)
}

/// The picture that is shown at this second.
#[tauri::command]
pub async fn still(path: PathBuf, second: f64, longest: u32) -> Told<Response> {
    let work = move || {
        let film = Film::open(&path)?;
        let go_on = |_| ControlFlow::Continue(());
        seen(longest, |output| film.write_one(Frames::At(second), Kind::Bmp, None, output, &go_on))
    };
    apart(work).await.map(|(_, picture)| Response::new(picture))
}

/// How often the best picture of a video and a sheet were asked for. Only the newest of each is still looked at.
static SEARCHES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Ends what nobody looks at any more.
pub fn rest() {
    for search in &SEARCHES {
        search.fetch_add(1, Ordering::Relaxed);
    }
}

/// Does this as long as it is the newest of its kind.
fn searched<T>(kind: usize, tell: &(dyn Fn(f32) + Sync), search: impl FnOnce(Progress) -> Result<T>) -> Result<T> {
    let newest = &SEARCHES[kind];
    let mine = newest.fetch_add(1, Ordering::Relaxed) + 1;
    search(&|done| {
        tell(done);
        if newest.load(Ordering::Relaxed) == mine { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
    })
}

/// The videos whose best picture was looked for, each with its size and date, and the second of that picture. To look again
/// would take as long again.
static FOUND: Mutex<Vec<(PathBuf, Option<Stamp>, f64)>> = Mutex::new(Vec::new());

type Stamp = (u64, SystemTime);

fn stamp(path: &Path) -> Option<Stamp> {
    let told = fs::metadata(path).ok()?;
    Some((told.len(), told.modified().ok()?))
}

fn found(path: &Path) -> Option<f64> {
    let (all, stamp) = (FOUND.lock().unwrap_or_else(PoisonError::into_inner), stamp(path)?);
    all.iter().find(|(known, of, _)| known == path && *of == Some(stamp)).map(|(.., second)| *second)
}

fn find(path: &Path, film: &Film, progress: Progress) -> Result<f64> {
    if let Some(second) = found(path) {
        return Ok(second);
    }
    let second = film.best(progress)?;
    let mut all = FOUND.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|(known, ..)| known != path);
    all.push((path.to_owned(), stamp(path), second));
    Ok(second)
}

/// A picture behind the eight bytes of a number.
fn numbered(number: f64, picture: &[u8]) -> Response {
    Response::new([&number.to_le_bytes(), picture].concat())
}

/// The second of the picture that shows best what is in the video, and the picture.
#[tauri::command]
pub async fn best_still(path: PathBuf, longest: u32) -> Told<Response> {
    let look = move |progress: Progress| {
        let film = Film::open(&path)?;
        let second = find(&path, &film, progress)?;
        seen(longest, |output| film.write_one(Frames::At(second), Kind::Bmp, None, output, progress).map(|_| second))
    };
    let (second, picture) = apart(move || searched(0, &|_| (), look)).await?;
    Ok(numbered(second, &picture))
}

/// How many pictures there are with one every so many seconds.
#[tauri::command]
pub async fn count_stills(path: PathBuf, every: f64, part: Option<(f64, Option<f64>)>) -> Told<usize> {
    let count = move || {
        let span = part.map(|part| media::span(&path, part)).transpose()?;
        Ok(Film::open(Stretch { path: &path, span, sound: None })?.count(Frames::Every(every)))
    };
    apart(count).await
}

/// The sheet in its own size, behind the number of its pictures.
#[tauri::command]
pub async fn contact_sheet(path: PathBuf, count: Option<usize>, news: Channel<f32>) -> Told<Response> {
    let tell = move |done| drop(news.send(done));
    let draw = move |progress: Progress| {
        let film = Film::open(&path)?;
        seen(u32::MAX, |output| film.write_sheet(count, (Kind::Bmp, None), output, progress).map(|(_, count)| count))
    };
    let (count, picture) = apart(move || searched(1, &tell, draw)).await?;
    Ok(numbered(count as f64, &picture))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_stays_whole_in_the_size_somebody_wrote() {
        assert_eq!(fitted((2000, 1000), (1200, None)), (1200, 600));
        assert_eq!(fitted((2000, 1000), (1200, Some(400))), (800, 400));
        assert_eq!(fitted((2000, 1000), (4000, Some(9000))), (4000, 2000));
        assert_eq!(fitted((2000, 10), (1, Some(1))), (1, 1));
    }

    #[test]
    fn a_wish_of_the_page_is_read() {
        let read = |text: &str| serde_json::from_str::<Stills>(text).unwrap().frames();
        assert_eq!(read(r#"{"way":"one","at":42}"#), Frames::At(42.0));
        assert_eq!(read(r#"{"way":"one","at":null}"#), Frames::Best);
        assert_eq!(read(r#"{"way":"several","every":0.5}"#), Frames::Every(0.5));
        assert_eq!(read(r#"{"way":"sheet","count":null,"size":[1200,null]}"#), Frames::Sheet(None));
        assert_eq!(read(r#"{"way":"moving"}"#), Frames::Moving);
        assert_eq!(read(r#"{"way":"sheet","count":12,"size":null}"#), Frames::Sheet(Some(12)));
    }
}
