//! What stands at the right edge of the screen while files are dragged there: the endings they can have. A file that is
//! dropped on one is converted at once.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use converter::convert::sure_offers;
use converter::kind::Kind;
use shell::edge::{Edge as Watch, News};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindowBuilder};

use crate::errands::Errands;
use crate::keeping::Keeping;
use crate::start::Wish;
use crate::{Gift, card, dress, is_our_page, making, show};

const EDGE: &str = "edge";
const WIDTH: f64 = 156.0;
/// Of a row with the gap below it, and of what is above and below all rows.
const ROW: f64 = 60.0;
const AROUND: f64 = 15.0;
/// So many endings are offered.
const MOST: usize = 4;
/// Where nobody sees it. Shown a second time a window would take the focus from the program that holds the files.
const AWAY: PhysicalPosition<i32> = PhysicalPosition::new(-32000, -32000);
/// Room beside it in which a hand that trembles does not lose it.
const BESIDE: f64 = 60.0;

#[derive(Default)]
pub struct Edge(Mutex<Now>);

#[derive(Default)]
struct Now {
    watch: Option<Watch>,
    files: Vec<PathBuf>,
    /// How often files came and went.
    turns: u64,
}

impl Edge {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Watches the edge, or no longer.
pub fn set(app: &AppHandle, is_wanted: bool) {
    // A script in hidden windows must not answer to the mouse of whoever sits here.
    if app.state::<card::IsHidden>().0 {
        return;
    }
    let edge = app.state::<Edge>();
    if is_wanted == edge.now().watch.is_some() {
        return;
    }
    let scale = app.primary_monitor().ok().flatten().map_or(1.0, |screen| screen.scale_factor());
    let teller = app.clone();
    let watch = is_wanted.then(|| {
        Watch::watch(((WIDTH + BESIDE) * scale) as i32, move |news| match news {
            News::Come { files, at } => come(&teller, files, at),
            News::Gone => gone(&teller),
        })
    });
    // The one before ends only after nobody holds the lock, since it may be telling something right now.
    let before = std::mem::replace(&mut edge.now().watch, watch);
    drop(before);
    if !is_wanted && let Some(window) = app.get_webview_window(EDGE) {
        let _ = window.destroy();
    }
}

/// What all of the files can become, by their names alone: nothing is read while somebody holds them.
fn endings(files: &[PathBuf]) -> Vec<&'static str> {
    let kind = |file: &PathBuf| Kind::ending(file.extension()?.to_str()?);
    let mut kinds: Vec<_> = files.iter().map(kind).collect();
    kinds.dedup();
    let Some(Some(first)) = kinds.first().copied() else { return Vec::new() };
    let fits =
        |to: &Kind| kinds.iter().all(|kind| kind.is_some_and(|kind| kind == *to || sure_offers(kind).any(|one| one == *to)));
    let all = sure_offers(first).filter(fits);
    all.filter_map(|to| to.endings().first().copied()).take(MOST).collect()
}

#[tauri::command(async)]
pub fn edge_endings(edge: State<Edge>) -> Vec<&'static str> {
    endings(&edge.now().files)
}

/// Lets the files that are held there become this, or shows them in the list.
#[tauri::command(async)]
pub fn drop_at_edge(app: AppHandle, edge: State<Edge>, to: Option<String>) {
    let files = std::mem::take(&mut edge.now().files);
    hide(&app);
    if files.is_empty() {
        return;
    }
    match to.as_deref().and_then(Kind::ending) {
        Some(to) => {
            let errand = app.state::<Errands>().take(files, Wish { to: Some(to), under: None });
            card::begin(&app, vec![errand]);
        }
        None => show(&app, Gift { files, wants_traces: false }, false),
    }
}

fn come(app: &AppHandle, files: Vec<PathBuf>, at: (i32, i32)) {
    let rows = endings(&files).len() + 1;
    let turn = {
        let edge = app.state::<Edge>();
        let mut now = edge.now();
        now.files = files;
        now.turns += 1;
        now.turns
    };
    let app = app.clone();
    thread::spawn(move || {
        if let Err(error) = stand(&app, rows, at) {
            eprintln!("{error}");
        }
        if app.state::<Edge>().now().turns != turn {
            hide(&app);
        }
    });
}

/// The files themselves stay until the next ones come: the page may still be telling where they were dropped. The window
/// stays for a while too, because it takes a moment to make and somebody who converts one file mostly has more.
fn gone(app: &AppHandle) {
    /// So long the drop itself needs to arrive.
    const DROPS: Duration = Duration::from_millis(300);
    const RESTS: Duration = Duration::from_secs(120);
    let turn = {
        let edge = app.state::<Edge>();
        let mut now = edge.now();
        now.turns += 1;
        now.turns
    };
    let app = app.clone();
    thread::spawn(move || {
        let is_newest = || app.state::<Edge>().now().turns == turn;
        thread::sleep(DROPS);
        if is_newest() {
            hide(&app);
        }
        thread::sleep(RESTS);
        let _making = making();
        if is_newest()
            && let Some(window) = app.get_webview_window(EDGE)
        {
            let _ = window.destroy();
        }
    });
}

fn hide(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(EDGE) {
        let _ = window.set_position(AWAY);
    }
}

fn stand(app: &AppHandle, rows: usize, at: (i32, i32)) -> tauri::Result<()> {
    let _making = making();
    let window = match app.get_webview_window(EDGE) {
        Some(window) => window,
        None => WebviewWindowBuilder::new(app, EDGE, WebviewUrl::default())
            .title("Converthing")
            .resizable(false)
            .maximizable(false)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(false)
            .focusable(false)
            .visible(false)
            .data_directory(app.state::<Keeping>().folder().to_owned())
            .on_navigation(is_our_page)
            .build()?,
    };
    dress(&window, app.state::<Keeping>().theme())?;
    let _ = window.emit("edge", ());
    let height = rows as f64 * ROW + AROUND;
    if let Some(screen) = window.monitor_from_point(f64::from(at.0), f64::from(at.1))? {
        let (scale, area) = (screen.scale_factor(), screen.work_area());
        let long = (height * scale) as i32;
        let lowest = area.position.y + area.size.height as i32 - long;
        let x = area.position.x + area.size.width as i32 - (WIDTH * scale) as i32;
        window.set_position(PhysicalPosition::new(x, (at.1 - long / 2).min(lowest).max(area.position.y)))?;
    }
    window.set_size(LogicalSize::new(WIDTH, height))?;
    window.show()?;
    if let Some(watch) = &app.state::<Edge>().now().watch {
        watch.is_ready();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(names: &[&str]) -> Vec<&'static str> {
        endings(&names.iter().map(PathBuf::from).collect::<Vec<_>>())
    }

    #[test]
    fn only_what_all_of_them_can_become_is_offered() {
        assert_eq!(of(&["a.heic"]).first(), Some(&"jpg"));
        assert_eq!(of(&["a.heic", "b.HEIC"]).len(), MOST);
        let two = of(&["a.heic", "b.pdf"]);
        assert!(two.contains(&"jpg") && !two.contains(&"docx"), "{two:?}");
        assert!(of(&["a.heic", "b.mp3"]).iter().all(|ending| *ending != "wav"));
        assert_eq!(of(&["a.heic", "folder"]), Vec::<&str>::new());
        assert_eq!(of(&["what.xyz"]), Vec::<&str>::new());
    }
}
