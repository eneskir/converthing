//! The window. What a file is and what it can become is for the converter to say; here it is only passed on.

mod about;
mod card;
mod desk;
mod edge;
mod errands;
mod files;
mod hiding;
mod keeping;
mod locked;
mod naming;
mod scan;
mod start;
mod stills;
mod telling;
mod tending;
mod titles;

use std::collections::hash_map::DefaultHasher;
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use converter::{aside, bind, media, touch};
use tauri::image::Image;
use tauri::ipc::{Channel, Response};
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, Theme, WebviewWindowBuilder, WindowEvent, include_image};

use desk::{Asked, Desk, Leaves, News, Slides, Why};
use errands::Errands;
use files::File;
use keeping::{Keeping, Look, Past, Settings, Shown, Slip};
use shell::keeper::{ANY_HAND, News as Kept, SENSES};
use shell::startup;
use start::Start;
use tending::{Folders, Tending};

type Told<T> = Result<T, String>;

fn words(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[tauri::command(async)]
fn files(paths: Vec<PathBuf>) -> Vec<File> {
    files::of(paths)
}

#[tauri::command(async)]
fn measures(path: PathBuf) -> Told<files::Measures> {
    files::measures(&path).map_err(words)
}

/// The measures of a file and a small picture of it.
#[tauri::command(async)]
fn look(path: PathBuf, longest: u32) -> Told<files::Sight> {
    files::look(&path, longest).map_err(words)
}

/// The picture of a file as WebP, or nothing.
#[tauri::command(async)]
fn preview(path: PathBuf, longest: u32) -> Told<Response> {
    files::look(&path, longest).map(|sight| Response::new(sight.picture.unwrap_or_default())).map_err(words)
}

/// The picture without its background, as PNG. It needs much memory, so there is one at a time.
#[tauri::command(async)]
fn cleared(path: PathBuf, longest: u32) -> Told<Response> {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    touch::preview(&path, longest).map(Response::new).map_err(words)
}

/// How often a sound was drawn to be looked at, for each way to draw one. Only the newest is still looked at.
static DRAWINGS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// The picture that a sound becomes.
#[tauri::command(async)]
fn drawn(path: PathBuf, look: media::Look, longest: u32, part: Option<(f64, Option<f64>)>) -> Told<Response> {
    let newest = &DRAWINGS[look as usize];
    let mine = newest.fetch_add(1, Ordering::Relaxed) + 1;
    let goes_on = |_| if newest.load(Ordering::Relaxed) == mine { ControlFlow::Continue(()) } else { ControlFlow::Break(()) };
    let span = part.map(|part| media::span(&path, part)).transpose().map_err(words)?;
    media::look_drawn(media::Stretch { path: &path, span, sound: None }, look, longest, &goes_on)
        .map(Response::new)
        .map_err(words)
}

/// What is seen while a sound plays that becomes a video.
#[tauri::command(async)]
fn standing(path: PathBuf, longest: u32) -> Told<Response> {
    desk::standing(&path, longest).map(Response::new).map_err(words)
}

#[tauri::command(async)]
fn form(path: PathBuf, text: String, size: (u32, u32)) -> Told<Option<files::Form>> {
    files::form(&path, &text, size).map_err(words)
}

#[tauri::command(async)]
fn convert(desk: State<Desk>, asked: Asked, news: Channel<News>) -> Vec<News> {
    desk.convert(&asked, &|told| drop(news.send(told)))
}

/// How many pages a file has that can go into a PDF.
#[tauri::command(async)]
fn pages(path: PathBuf) -> Result<usize, Why> {
    bind::count(&path).map_err(|error| Why::of(&error))
}

/// A picture of one page.
#[tauri::command(async)]
fn leaf(path: PathBuf, number: usize, longest: u32) -> Told<Response> {
    bind::look(&path, number, longest).map(Response::new).map_err(words)
}

/// A picture of the sheet of paper in a photo. Empty when it stays as it is.
#[tauri::command(async)]
fn straight_leaf(path: PathBuf, number: usize, longest: u32) -> Told<Response> {
    bind::look_straight(&path, number, longest).map(|picture| Response::new(picture.unwrap_or_default())).map_err(words)
}

#[tauri::command(async)]
fn bind_pages(desk: State<Desk>, asked: Leaves, news: Channel<News>) -> News {
    desk.bind(&asked, &|told| drop(news.send(told)))
}

#[tauri::command(async)]
fn show_pictures(desk: State<Desk>, asked: Slides, news: Channel<News>) -> News {
    desk.show(&asked, &|told| drop(news.send(told)))
}

#[tauri::command]
fn stop(desk: State<Desk>) {
    desk.stop();
}

#[tauri::command(async)]
fn choose_files(window: tauri::WebviewWindow) -> Told<Vec<PathBuf>> {
    shell::dialog::files(owner(&window)?).map_err(words)
}

#[tauri::command(async)]
fn choose_folder(window: tauri::WebviewWindow) -> Told<Option<PathBuf>> {
    shell::dialog::folder(owner(&window)?).map_err(words)
}

/// Shows the files in the file explorer, marked.
#[tauri::command(async)]
fn reveal(paths: Vec<PathBuf>) -> Told<()> {
    shell::dialog::reveal(&paths).map_err(words)
}

#[tauri::command(async)]
fn settings(keeping: State<Keeping>) -> Shown {
    keeping.shown()
}

#[tauri::command(async)]
fn change_settings(app: AppHandle, keeping: State<Keeping>, settings: Settings) -> Told<Shown> {
    let watched = watches(&app);
    keeping.change(settings).map_err(words)?;
    tidy(&app);
    edge::set(&app, keeping.has_edge());
    go_on_without_window(&app, watched);
    for window in app.webview_windows().values() {
        dress(window, keeping.theme()).map_err(words)?;
    }
    if let Some(tray) = app.tray_by_id(TRAY) {
        tray.set_menu(Some(tray_menu(&app).map_err(words)?)).map_err(words)?;
    }
    Ok(keeping.shown())
}

/// Whether something happens by itself, in folders or at the edge of the screen, also while no window is open.
fn watches(app: &AppHandle) -> bool {
    app.state::<Keeping>().watches() || app.state::<Keeping>().has_edge() || app.state::<Tending>().works()
}

fn go_on_without_window(app: &AppHandle, watched: bool) {
    let is_wanted = watches(app);
    if is_wanted != watched {
        startup::set(is_wanted);
    }
    show_in_tray(app, is_wanted);
}

#[tauri::command(async)]
fn formats() -> Vec<files::Format> {
    files::formats()
}

#[tauri::command(async)]
fn folders(tending: State<Tending>) -> Told<Folders> {
    tending.folders().map_err(words)
}

#[tauri::command(async)]
fn change_folders(app: AppHandle, tending: State<Tending>, rules: Vec<tending::Rule>) -> Told<Folders> {
    let watched = watches(&app);
    let done = tending.change(rules).map_err(words);
    go_on_without_window(&app, watched);
    done
}

#[tauri::command(async)]
fn convert_there(tending: State<Tending>, id: u32) {
    tending.convert_there(id);
}

#[tauri::command(async)]
fn stop_there(tending: State<Tending>) -> Told<()> {
    tending.stop_there().map_err(words)
}

fn tidy(app: &AppHandle) {
    converter::place::sweep(&std::env::temp_dir());
    if let Some(Err(error)) = app.try_state::<Keeping>().map(|keeping| keeping.tidy()) {
        eprintln!("{error}");
    }
}

#[tauri::command(async)]
fn history(keeping: State<Keeping>) -> Told<Vec<Past>> {
    keeping.past().map_err(words)
}

#[tauri::command(async)]
fn undo(keeping: State<Keeping>, id: String) -> Told<()> {
    keeping.undo(&id)
}

#[tauri::command(async)]
fn slips(keeping: State<Keeping>) -> Vec<Slip> {
    keeping.slips()
}

#[tauri::command(async)]
fn mend(app: AppHandle, keeping: State<Keeping>, path: PathBuf, ending: Option<String>) -> Told<()> {
    let done = keeping.mend(&path, ending.as_deref());
    if done.is_ok() {
        card::settle_apart(&app);
    }
    done
}

#[tauri::command(async)]
fn leave(app: AppHandle, keeping: State<Keeping>, path: PathBuf) {
    keeping.leave(&path);
    card::settle_apart(&app);
}

/// Files that somebody gave the program from outside, for the page to take.
#[derive(Default)]
struct Given(Mutex<Gift>);

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Gift {
    files: Vec<PathBuf>,
    /// Whether to show what they tell beside what they show.
    wants_traces: bool,
}

#[tauri::command]
fn given(given: State<Given>) -> Gift {
    std::mem::take(&mut *given.0.lock().unwrap_or_else(PoisonError::into_inner))
}

fn owner(window: &tauri::WebviewWindow) -> Told<isize> {
    window.hwnd().map(|handle| handle.0 as isize).map_err(words)
}

fn is_our_page(address: &tauri::Url) -> bool {
    address.host_str() == Some("tauri.localhost") || cfg!(debug_assertions) && address.host_str() == Some("localhost")
}

/// Does what a start asks for.
fn answer(app: &AppHandle, start: Start) {
    if start.is_quiet {
        return rest(app);
    }
    if let Some(paste) = start.paste {
        return card::paste(app, paste);
    }
    let (is_hidden, wish, wants_traces) = (start.is_hidden, start.wish, start.wants_traces);
    let files = start.files().unwrap_or_else(|error| {
        eprintln!("{error}");
        Vec::new()
    });
    let Some(wish) = wish.filter(|_| !files.is_empty()) else { return show(app, Gift { files, wants_traces }, is_hidden) };
    let errand = app.state::<Errands>().take(files, wish);
    card::begin(app, vec![errand]);
}

fn show(app: &AppHandle, gift: Gift, is_hidden: bool) {
    let given = app.state::<Given>();
    let mut given = given.0.lock().unwrap_or_else(PoisonError::into_inner);
    given.wants_traces = gift.wants_traces;
    given.files.extend(gift.files);
    drop(given);
    let _ = app.emit("given", ());
    open_window(app, is_hidden);
}

fn is_needed(app: &AppHandle) -> bool {
    OPENING.load(Ordering::SeqCst) > 0 || watches(app) || app.state::<Errands>().are_open()
}

/// Ends the program when nothing is left for it to do.
fn rest(app: &AppHandle) {
    let _making = making();
    if app.webview_windows().is_empty() && !is_needed(app) {
        app.exit(0);
    }
}

/// How many windows are on their way.
static OPENING: AtomicUsize = AtomicUsize::new(0);

/// Keeps the program alive until the window is there: the last one may close meanwhile.
struct Opening;

impl Opening {
    fn begin() -> Self {
        OPENING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        OPENING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Held while a window is made: asked for twice at once, it is made once.
fn making() -> MutexGuard<'static, ()> {
    static MAKING: Mutex<()> = Mutex::new(());
    MAKING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Makes the window, which cannot be done on the thread that hands out events.
fn open_window(app: &AppHandle, is_hidden: bool) {
    let app = app.clone();
    let opening = Opening::begin();
    std::thread::spawn(move || {
        let making = making();
        let made = match app.get_webview_window(WINDOW) {
            Some(window) => Ok(window),
            None => make_window(&app),
        };
        drop((making, opening));
        let shown = made.and_then(|window| {
            if is_hidden {
                return Ok(());
            }
            window.show().and_then(|()| window.unminimize()).and_then(|()| window.set_focus())
        });
        if let Err(error) = shown {
            eprintln!("{error}");
            rest(&app);
        }
    });
}

/// The mark, drawn anew for each size: Windows blurs a large one when it makes it small.
const MARKS: [Image; 7] = [
    include_image!("icons/16.png"),
    include_image!("icons/20.png"),
    include_image!("icons/24.png"),
    include_image!("icons/32.png"),
    include_image!("icons/36.png"),
    include_image!("icons/40.png"),
    include_image!("icons/48.png"),
];
const ON_THE_TASKBAR: f64 = 24.0;
const BESIDE_THE_CLOCK: f64 = 16.0;

fn mark(side: f64, scale: f64) -> Image<'static> {
    let [.., largest] = MARKS;
    MARKS.into_iter().find(|drawn| f64::from(drawn.width()) >= side * scale).unwrap_or(largest)
}

fn make_window(app: &AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let window = app.config().app.windows.first().cloned().ok_or(tauri::Error::WindowNotFound)?;
    let window = WebviewWindowBuilder::from_config(app, &window)?
        .visible(false)
        .data_directory(app.state::<Keeping>().folder().to_owned())
        .on_navigation(is_our_page)
        // Nothing that is typed here is kept to be proposed later.
        .general_autofill_enabled(false)
        .build()?;
    window.set_icon(mark(ON_THE_TASKBAR, window.scale_factor()?))?;
    dress(&window, app.state::<Keeping>().theme())?;
    Ok(window)
}

/// What shows before the page is drawn, and at the edges while the window grows, has the colour of the page.
fn dress(window: &tauri::WebviewWindow, look: Option<Look>) -> tauri::Result<()> {
    window.set_theme(look.map(|look| match look {
        Look::Light => Theme::Light,
        Look::Dark => Theme::Dark,
    }))?;
    let paper = match (window.theme()? == Theme::Dark, window.label() == WINDOW) {
        (true, true) => [0x19; 3],
        (true, false) => [0x28; 3],
        (false, true) => [0xff; 3],
        (false, false) => [0xf1; 3],
    };
    window.set_background_color(Some(paper.into()))
}

/// Closing ends what is under way. The window goes entirely, because it holds most of the memory.
fn close_window(window: &tauri::Window) {
    let _ = window.hide();
    let window = window.clone();
    std::thread::spawn(move || {
        window.state::<Desk>().stop_and_wait();
        if !window.is_visible().unwrap_or(false) {
            let _ = window.destroy();
            for drawing in &DRAWINGS {
                drawing.fetch_add(1, Ordering::Relaxed);
            }
            stills::rest();
            aside::rest();
        }
    });
}

/// Ends the program when nothing half made is left.
fn quit(app: &AppHandle) {
    for window in app.webview_windows().values() {
        let _ = window.hide();
    }
    let app = app.clone();
    std::thread::spawn(move || {
        app.state::<Desk>().stop_and_wait();
        app.state::<Errands>().stop_and_wait();
        app.state::<Tending>().stop();
        app.state::<Keeping>().stop();
        app.exit(0);
    });
}

/// While folders are watched the program goes on without its window, and this is where it is seen.
fn show_in_tray(app: &AppHandle, is_there: bool) {
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_visible(is_there);
    }
}

fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let chosen = app.state::<Keeping>().language();
    let [open, quit] = match chosen.as_deref().unwrap_or_else(|| shell::dialog::language()) {
        "de" => ["Converthing öffnen", "Beenden"],
        "es" => ["Abrir Converthing", "Salir"],
        "fr" => ["Ouvrir Converthing", "Quitter"],
        "pt" => ["Abrir o Converthing", "Sair"],
        "tr" => ["Converthing'i aç", "Kapat"],
        "zh" => ["打开 Converthing", "退出"],
        _ => ["Open Converthing", "Quit"],
    };
    MenuBuilder::new(app)
        .item(&MenuItemBuilder::with_id("open", open).build(app)?)
        .item(&MenuItemBuilder::with_id("quit", quit).build(app)?)
        .build()
}

fn make_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = tray_menu(app)?;
    let scale = app.primary_monitor()?.map_or(1.0, |screen| screen.scale_factor());
    let tray = TrayIconBuilder::with_id(TRAY)
        .icon(mark(BESIDE_THE_CLOCK, scale))
        .tooltip("Converthing")
        .menu(&menu)
        .show_menu_on_left_click(false);
    tray.on_menu_event(|app, event| match event.id.as_ref() {
        "quit" => quit(app),
        _ => open_window(app, false),
    })
    .on_tray_icon_event(|tray, event| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
            open_window(tray.app_handle(), false);
        }
    })
    .build(app)?;
    Ok(())
}

fn keep(app: &AppHandle, start: &Start) -> Result<Keeping, Box<dyn std::error::Error>> {
    let places = app.path();
    let usual = [
        places.desktop_dir(),
        places.download_dir(),
        places.document_dir(),
        places.picture_dir(),
        places.video_dir(),
        places.audio_dir(),
    ];
    let teller = app.clone();
    let tell = Arc::new(move |news| {
        match &news {
            Kept::Converted(_) => tidy(&teller),
            Kept::Slipped { new, .. } => card::slipped(&teller, new.clone()),
            Kept::GivenBack { old, why } => card::given_back(&teller, old.clone(), why),
            Kept::Renamed { .. } => card::settle_apart(&teller),
            _ => {}
        }
        if matches!(news, Kept::Converted(_) | Kept::TakenBack(_) | Kept::Slipped { .. } | Kept::Renamed { .. }) {
            let _ = teller.emit("changed", ());
        }
    });
    let data = start.data.clone().map_or_else(|| places.app_local_data_dir(), Ok)?;
    let beside = data.join("originals");
    let originals =
        if start.data.is_some() || beside.exists() { beside } else { places.home_dir()?.join("Converthing/Originals") };
    // Whoever works in hidden windows is a script, and so are its hands.
    let senses = if start.is_hidden && start.data.is_some() { ANY_HAND } else { SENSES };
    Ok(Keeping::open(&data, originals, usual.into_iter().flatten().collect(), senses, tell)?)
}

const WINDOW: &str = "main";
const TRAY: &str = "tray";

pub fn run() {
    if aside::begin() {
        return;
    }
    let here = std::env::current_dir().unwrap_or_default();
    let mut start = Start::from(std::env::args_os().skip(1), &here);
    start.is_quiet |= startup::is_by_windows();
    let mut context = tauri::generate_context!();
    if let Some(data) = &start.data {
        // Another place is another program: it does not hand its work to the one that already runs.
        let mut place = DefaultHasher::new();
        // However it is written, it is the same place.
        let _ = std::fs::create_dir_all(data);
        data.canonicalize().unwrap_or_else(|_| data.clone()).to_string_lossy().to_lowercase().hash(&mut place);
        context.config_mut().identifier += &format!(".{:x}", place.finish());
    }
    let done = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, words, folder| {
            answer(app, Start::from(words.into_iter().skip(1).map(OsString::from), folder.as_ref()));
        }))
        .manage(Desk::default())
        .manage(Errands::default())
        .manage(edge::Edge::default())
        .manage(hiding::Hiding::default())
        .manage(scan::Scanning::default())
        .manage(naming::Naming::default())
        .manage(Given::default())
        .invoke_handler(tauri::generate_handler![
            files,
            measures,
            look,
            preview,
            drawn,
            standing,
            cleared,
            form,
            convert,
            pages,
            leaf,
            straight_leaf,
            stills::still,
            stills::best_still,
            stills::count_stills,
            stills::contact_sheet,
            bind_pages,
            show_pictures,
            hiding::find_private,
            hiding::find_words,
            hiding::leave_private,
            hiding::hide,
            scan::read_scan,
            scan::leave_scan,
            naming::names,
            naming::leave_names,
            naming::rename,
            formats,
            folders,
            change_folders,
            convert_there,
            stop_there,
            stop,
            choose_files,
            choose_folder,
            reveal,
            settings,
            change_settings,
            history,
            undo,
            slips,
            mend,
            leave,
            given,
            telling::traces,
            telling::compare,
            telling::loudness,
            telling::voices,
            telling::cares,
            about::about,
            titles::beside,
            titles::line,
            titles::code,
            card::card,
            card::fit_card,
            card::stop_card,
            card::try_card_again,
            card::reveal_card,
            card::open_from_card,
            card::close_card,
            edge::edge_endings,
            edge::drop_at_edge
        ])
        .setup(move |app| {
            let keeping = keep(app.handle(), &start)?;
            let teller = app.handle().clone();
            let tending = Tending::open(keeping.folder(), move || drop(teller.emit("tended", ())));
            app.manage(keeping);
            app.manage(tending);
            app.manage(card::IsHidden(start.is_hidden));
            edge::set(app.handle(), app.state::<Keeping>().has_edge());
            let teller = app.handle().clone();
            std::thread::spawn(move || tidy(&teller));
            make_tray(app.handle())?;
            show_in_tray(app.handle(), watches(app.handle()));
            answer(app.handle(), start);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == WINDOW
            {
                api.prevent_close();
                close_window(window);
            }
        })
        .build(context);
    match done {
        // Without its window the program goes on only while it is needed.
        Ok(app) => app.run(|app, event| {
            if let RunEvent::ExitRequested { code: None, api, .. } = event
                && is_needed(app)
            {
                api.prevent_exit();
            }
        }),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_is_never_made_larger_while_a_larger_one_is_drawn() {
        let sides = [(16.0, 1.0), (16.0, 1.25), (16.0, 1.5), (24.0, 1.25), (24.0, 2.0), (24.0, 3.0)];
        assert_eq!(sides.map(|(side, scale)| mark(side, scale).width()), [16, 20, 24, 32, 48, 48]);
    }
}
