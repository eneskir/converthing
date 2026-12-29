//! The small window, the card. It shows how far the work is that was asked for without the large window, what became
//! nothing, and endings that were written wrong while the large window was closed. With nothing to say it goes.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use converter::error::Error;
use converter::pasted::Copied;
use converter::pasted::clipboard::Open;
use serde::Serialize;
use shell::store;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::desk::Why;
use crate::errands::{Card, Errand, Errands};
use crate::keeping::{Keeping, Slip};
use crate::start::Paste;
use crate::{Gift, Opening, Told, WINDOW, dress, is_our_page, making, rest, show, words};

const CARD: &str = "card";
const WIDTH: f64 = 380.0;
/// From the edges of the screen.
const MARGIN: f64 = 16.0;
/// Work that is over sooner shows no window: the results simply are there.
const PATIENCE: Duration = Duration::from_secs(1);
const BETWEEN_NEWS: u64 = 100;

/// Whether windows are made and not shown, to work in them from outside.
pub struct IsHidden(pub bool);

#[derive(Serialize)]
pub struct Shown {
    #[serde(flatten)]
    card: Card,
    slips: Vec<Slip>,
}

#[tauri::command(async)]
pub fn card(errands: State<Errands>, keeping: State<Keeping>) -> Shown {
    let card = errands.card().clone();
    let slips = keeping.slips().into_iter().filter(|slip| card.slips.contains(&slip.new)).collect();
    Shown { card, slips }
}

/// The page tells how high it is, and the window becomes that and stands in the corner beside the clock.
#[tauri::command(async)]
pub fn fit_card(window: WebviewWindow, is_hidden: State<IsHidden>, height: f64) -> Told<()> {
    let screen = if window.is_visible().map_err(words)? {
        window.current_monitor()
    } else {
        window.cursor_position().and_then(|at| window.monitor_from_point(at.x, at.y))
    };
    if let Some(screen) = screen.map_err(words)?.or(window.primary_monitor().map_err(words)?) {
        let (scale, area) = (screen.scale_factor(), screen.work_area());
        let corner = |from: i32, side: u32, own: f64| from + side as i32 - ((own + MARGIN) * scale).round() as i32;
        let place = PhysicalPosition::new(
            corner(area.position.x, area.size.width, WIDTH),
            corner(area.position.y, area.size.height, height),
        );
        window.set_position(place).map_err(words)?;
    }
    window.set_size(LogicalSize::new(WIDTH, height)).map_err(words)?;
    if is_hidden.0 { Ok(()) } else { window.show().map_err(words) }
}

#[tauri::command]
pub fn stop_card(errands: State<Errands>) {
    errands.stop();
}

#[tauri::command(async)]
pub fn try_card_again(app: AppHandle, errands: State<Errands>) {
    begin(&app, errands.take_again());
}

/// Marks the results in the file explorer.
#[tauri::command(async)]
pub fn reveal_card(errands: State<Errands>) -> Told<()> {
    let made = errands.card().made.clone();
    shell::dialog::reveal(&made).map_err(words)
}

/// Opens a file in the large window, where more can be chosen.
#[tauri::command(async)]
pub fn open_from_card(app: AppHandle, errands: State<Errands>, is_hidden: State<IsHidden>, path: PathBuf) {
    errands.leave(&path);
    show(&app, Gift { files: vec![path], wants_traces: false }, is_hidden.0);
    settle(&app);
}

#[tauri::command(async)]
pub fn close_card(app: AppHandle, errands: State<Errands>) {
    errands.forget();
    close(&app);
}

/// Makes files of what was copied.
pub fn paste(app: &AppHandle, paste: Paste) {
    let app = app.clone();
    let opening = Opening::begin();
    thread::spawn(move || {
        let errands = app.state::<Errands>();
        let copied = Open::wait().map_err(Error::from).and_then(|clipboard| Copied::take(&clipboard, paste.to));
        match copied {
            Ok(copied) => {
                let errand = errands.take_copied(copied, paste);
                drop(opening);
                begin(&app, vec![errand]);
            }
            Err(error) => {
                errands.given_back(paste.folder.join(paste.named), Why::of(&error));
                drop(opening);
                settle(&app);
            }
        }
    });
}

/// Works through the errands and shows the card when that takes long.
pub fn begin(app: &AppHandle, errands: Vec<Errand>) {
    for errand in errands {
        let app = app.clone();
        thread::spawn(move || {
            let last = AtomicU64::new(0);
            let tell = || {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
                if now >= last.load(Ordering::Relaxed) + BETWEEN_NEWS {
                    last.store(now, Ordering::Relaxed);
                    let _ = app.emit(CARD, ());
                }
            };
            app.state::<Errands>().run(errand, app.state::<Keeping>().save_in(), &tell);
            settle(&app);
        });
    }
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(PATIENCE);
        if app.state::<Errands>().are_open() {
            open(&app);
        }
    });
}

/// A file got an ending that is none. The large window tells it itself.
pub fn slipped(app: &AppHandle, file: PathBuf) {
    if app.get_webview_window(WINDOW).is_none() {
        app.state::<Errands>().card().slips.push(file);
        settle_apart(app);
    }
}

/// A file could not become what its new name says.
pub fn given_back(app: &AppHandle, file: PathBuf, why: &store::Error) {
    let is_stopped = matches!(why, store::Error::Convert(converter::error::Error::Stopped));
    if !is_stopped && app.get_webview_window(WINDOW).is_none() {
        app.state::<Errands>().given_back(file, Why::from(why));
        settle_apart(app);
    }
}

/// For the watcher, which may be about to be stopped by somebody who waits for it.
pub fn settle_apart(app: &AppHandle) {
    let app = app.clone();
    thread::spawn(move || settle(&app));
}

/// Shows the card while there is something to see, and ends it when there is not.
fn settle(app: &AppHandle) {
    let errands = app.state::<Errands>();
    let slips = app.state::<Keeping>().slips();
    let mut card = errands.card();
    card.slips.retain(|file| slips.iter().any(|slip| slip.new == *file));
    let (asks, has_slips) = (card.asks(), !card.slips.is_empty());
    drop(card);
    let is_working = errands.are_open();
    if asks && !is_working || has_slips {
        open(app);
    } else if !is_working {
        errands.forget();
        close(app);
    }
    let _ = app.emit(CARD, ());
}

fn open(app: &AppHandle) {
    let opening = Opening::begin();
    let making = making();
    if app.get_webview_window(CARD).is_some() {
        drop((making, opening));
        // It may be closing right now, and was told to wait for this one.
        return rest(app);
    }
    let made = make(app);
    drop((making, opening));
    match made {
        // What it was to show may have ended while it was made, and then nobody else closes it.
        Ok(()) => settle_apart(app),
        Err(error) => {
            eprintln!("{error}");
            rest(app);
        }
    }
}

fn make(app: &AppHandle) -> tauri::Result<()> {
    let keeping = app.state::<Keeping>();
    let window = WebviewWindowBuilder::new(app, CARD, WebviewUrl::default())
        .title("Converthing")
        .inner_size(WIDTH, 120.0)
        .resizable(false)
        .maximizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        // It comes while somebody works in another program.
        .focused(false)
        .visible(false)
        .data_directory(keeping.folder().to_owned())
        .on_navigation(is_our_page)
        .build()?;
    dress(&window, keeping.theme())
}

fn close(app: &AppHandle) {
    match app.get_webview_window(CARD) {
        Some(window) => drop(window.destroy()),
        None => rest(app),
    }
}
