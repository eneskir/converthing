//! Has Word, Excel and PowerPoint write a document in another kind. Nothing of them is seen, and the document is only read.

mod copy;
mod object;
mod process;

use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

use copy::Copy;
pub use copy::is_locked;
use object::{Object, Result as Asked, Trouble, is_known, none};
use process::{Own, Running, Shown, Turn, running};
use tether::Tie;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Variant::VARIANT;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Program {
    Word,
    Excel,
    PowerPoint,
}

impl Program {
    /// Whether this computer has it.
    pub fn is_there(self) -> bool {
        is_known(self.name())
    }

    fn name(self) -> &'static str {
        match self {
            Self::Word => "Word.Application",
            Self::Excel => "Excel.Application",
            Self::PowerPoint => "PowerPoint.Application",
        }
    }

    fn ending(self, to: To) -> &'static str {
        match (to, self) {
            (To::Pdf, _) => "pdf",
            (To::Usual, Self::Word) => "docx",
            (To::Usual, Self::Excel) => "xlsx",
            (To::Usual, Self::PowerPoint) => "pptx",
            (To::Open, Self::Word) => "odt",
            (To::Open, Self::Excel) => "ods",
            (To::Open, Self::PowerPoint) => "odp",
        }
    }

    fn file(self) -> &'static str {
        match self {
            Self::Word => "WINWORD.EXE",
            Self::Excel => "EXCEL.EXE",
            Self::PowerPoint => "POWERPNT.EXE",
        }
    }

    /// What Windows calls the kind of its main window.
    fn window(self) -> &'static str {
        match self {
            Self::Word => "OpusApp",
            Self::Excel => "XLMAIN",
            Self::PowerPoint => "PPTFrameClass",
        }
    }

    fn documents(self) -> &'static str {
        match self {
            Self::Word => "Documents",
            Self::Excel => "Workbooks",
            Self::PowerPoint => "Presentations",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum To {
    Pdf,
    /// The kind that the program itself writes today: docx, xlsx, pptx.
    Usual,
    /// The kind of LibreOffice and others: odt, ods, odp.
    Open,
}

#[derive(Debug)]
pub enum Fault {
    Missing,
    /// It opens only with a password.
    Locked,
    Stopped,
    /// The program asked something.
    Asked,
    /// The program did nothing any more.
    Stuck,
    /// In the words of the program.
    Said(String),
    /// The document could not be read, or the result not be written.
    Io(io::Error),
}

/// What the result does not have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lost {
    Comments,
    /// Changes that were marked, to be taken or not.
    Marks,
    Macros,
    Notes,
}

/// What the program says of the document that it wrote.
#[derive(Debug, Default)]
pub struct Done {
    pub lost: Vec<Lost>,
    /// The names of all sheets of a workbook, which Excel changes in files of OpenDocument.
    pub sheets: Vec<String>,
}

impl From<Vec<Lost>> for Done {
    fn from(lost: Vec<Lost>) -> Self {
        Self { lost, sheets: Vec::new() }
    }
}

/// Nobody has this one. Without any, a locked document would make the program ask for it.
const NO_PASSWORD: &str = "no password \u{2718}";

/// The program sees the document as `name`, whose ending tells it what that is. One that only fell silent, as happens on a busy
/// computer, is started once more.
pub fn write(
    program: Program,
    input: &Path,
    name: &OsStr,
    to: To,
    output: &Path,
    mut goes_on: impl FnMut() -> bool,
) -> Result<Done, Fault> {
    match write_once(program, input, name, to, output, &mut goes_on) {
        Err(Fault::Stuck) if !is_shared(program, &running(program.file())) => {
            write_once(program, input, name, to, output, &mut goes_on)
        }
        done => done,
    }
}

/// PowerPoint is there only once, also for a person who works in it.
fn is_shared(program: Program, running: &[Running]) -> bool {
    program == Program::PowerPoint && !running.is_empty()
}

fn write_once(
    program: Program,
    input: &Path,
    name: &OsStr,
    to: To,
    output: &Path,
    goes_on: &mut impl FnMut() -> bool,
) -> Result<Done, Fault> {
    const LOOK: Duration = Duration::from_millis(50);
    if !is_known(program.name()) {
        return Err(Fault::Missing);
    }
    // One at a time: PowerPoint is there only once, and who is done first would close it for the other.
    let _turn = loop {
        match Turn::wait(LOOK) {
            Ok(Some(turn)) => break turn,
            Ok(None) if !goes_on() => return Err(Fault::Stopped),
            Ok(None) => {}
            Err(error) => return Err(Fault::Io(error)),
        }
    };
    let copy = Copy::of(input, name).map_err(Fault::Io)?;
    let result = copy.result(program.ending(to));
    let before = running(program.file());
    let is_shared = is_shared(program, &before);
    let (tell, hear) = channel();
    let [from, into] = [&copy.path, &result].map(|path| path.to_string_lossy().into_owned());
    let state = Arc::new(State::default());
    let theirs = Arc::clone(&state);
    thread::spawn(move || {
        let _ = tell.send(with_com(|| work(program, is_shared, &from, to, &into, &theirs)));
    });
    let mut watch = Watch::new();
    let mut whose = Whose::Unknown;
    let why = loop {
        whose = whose.now(program, &before, state.has_started.load(Ordering::Relaxed));
        match hear.recv_timeout(LOOK) {
            Ok(answer) => {
                // The next turn begins with none of ours there, and none is cut off while it closes.
                whose.leave(program);
                if answer.is_err() && fs::read(input).is_ok_and(|document| is_locked(&document)) {
                    return Err(Fault::Locked);
                }
                let done = answer?;
                fs::copy(result, output).map_err(Fault::Io)?;
                return Ok(done);
            }
            Err(RecvTimeoutError::Disconnected) => return Err(Fault::Said(format!("{} ended by itself", program.file()))),
            Err(RecvTimeoutError::Timeout) if !goes_on() => break Fault::Stopped,
            Err(RecvTimeoutError::Timeout) if watch.is_stuck(whose.own()) => break Fault::Stuck,
            Err(RecvTimeoutError::Timeout) if whose.asks(program) => break Fault::Asked,
            Err(RecvTimeoutError::Timeout) => {}
        }
    };
    // One that still works finishes its step and closes by itself. One that somebody else works in is never ended.
    state.is_over.store(true, Ordering::Relaxed);
    let now = Instant::now();
    let patience = Duration::from_secs(if matches!(why, Fault::Stuck | Fault::Asked) { 0 } else { 15 });
    while now.elapsed() < patience + Duration::from_secs(20) {
        whose = whose.now(program, &before, state.has_started.load(Ordering::Relaxed));
        if whose.asks(program) || now.elapsed() >= patience {
            whose.own().into_iter().for_each(Own::end);
        }
        if !matches!(hear.recv_timeout(LOOK), Err(RecvTimeoutError::Timeout)) {
            whose.leave(program);
            break;
        }
    }
    Err(why)
}

/// What the one who waits and the one who asks the program know of each other.
#[derive(Default)]
struct State {
    has_started: AtomicBool,
    is_over: AtomicBool,
}

/// Who has the program that does the work.
enum Whose {
    /// It has not started, or it was there before.
    Unknown,
    Ours(Own, Option<Tie>),
    /// It was ours, and then a person opened something in it. It is neither hidden nor ended any more.
    Theirs,
}

impl Whose {
    fn now(self, program: Program, before: &[Running], has_started: bool) -> Self {
        match self {
            Self::Unknown => started(program, before).map_or(Self::Unknown, |own| Self::Ours(own, None)),
            Self::Ours(own, tie) if own.shows(program.window()) == Shown::Works => {
                // Without a tie it stays anyway.
                let _ = tie.map(|tie| tie.loosen());
                Self::Theirs
            }
            Self::Ours(own, None) if has_started => {
                let tie = own.tie().ok();
                Self::Ours(own, tie)
            }
            same => same,
        }
    }

    fn own(&self) -> Option<&Own> {
        if let Self::Ours(own, _) = self { Some(own) } else { None }
    }

    /// Whether it waits for an answer. The question is gone from the screen after this, and so is a bar that tells how far it is.
    fn asks(&self, program: Program) -> bool {
        let Some(own) = self.own() else { return false };
        let shown = own.shows(program.window());
        if matches!(shown, Shown::Asks | Shown::Progress) {
            own.hide();
        }
        shown == Shown::Asks
    }

    /// Waits until it is gone, unless a person has something open in it by now.
    fn leave(self, program: Program) {
        let now = Instant::now();
        let mut whose = self;
        while let Self::Ours(own, _) = &whose {
            if own.is_gone_within(Duration::from_millis(50)) || now.elapsed() > Duration::from_secs(10) {
                return;
            }
            whose = whose.now(program, &[], false);
        }
    }
}

/// The program that was started here. With two new ones nobody knows which it is; then none is ended by force.
fn started(program: Program, before: &[Running]) -> Option<Own> {
    let new: Vec<_> = running(program.file()).into_iter().filter(|one| one.is_asked_for && !before.contains(one)).collect();
    if let [one] = new[..] { Own::of(one.number).ok() } else { None }
}

/// Whether the program still does anything.
struct Watch {
    worked: Duration,
    since: Instant,
}

impl Watch {
    fn new() -> Self {
        Self { worked: Duration::ZERO, since: Instant::now() }
    }

    fn is_stuck(&mut self, own: Option<&Own>) -> bool {
        /// It works a little even while it waits.
        const A_LITTLE: Duration = Duration::from_millis(300);
        const QUIET: Duration = Duration::from_secs(60);
        /// For the start, and for one that is shared, of which nothing can be told.
        const PATIENCE: Duration = Duration::from_secs(300);
        let Some(own) = own else { return self.since.elapsed() > PATIENCE };
        let worked = own.worked();
        if worked > self.worked + A_LITTLE {
            *self = Self { worked, since: Instant::now() };
        }
        self.since.elapsed() > QUIET
    }
}

impl From<Trouble> for Fault {
    fn from(Trouble { number, words }: Trouble) -> Self {
        /// Word: the password is not the right one.
        const WRONG_PASSWORD: i32 = 0x800A_1520_u32 as i32;
        if number == WRONG_PASSWORD { Self::Locked } else { Self::Said(format!("{} ({number:08X})", words.trim())) }
    }
}

fn with_com<T>(work: impl FnOnce() -> Asked<T>) -> Asked<T> {
    // SAFETY: this thread is new and ends right after; whatever `work` made of COM is gone when it returns.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let answer = work();
        CoUninitialize();
        answer
    }
}

macro_rules! given {
    ($($value:expr),* $(,)?) => { vec![$(VARIANT::from($value)),*] };
}

fn work(program: Program, is_shared: bool, input: &str, to: To, output: &str, state: &State) -> Asked<Done> {
    let app = Object::start(program.name())?;
    state.has_started.store(true, Ordering::Relaxed);
    let done = match program {
        _ if state.is_over.load(Ordering::Relaxed) => Ok(Done::default()),
        Program::Word => word(&app, input, to, output).map(Done::from),
        Program::Excel => excel(&app, input, to, output),
        Program::PowerPoint => power_point(&app, input, to, output).map(Done::from),
    };
    // Whatever was asked is done or has failed by now.
    if program == Program::Word {
        // With two of them open, the later one could not write the page that all share, and would say so on the screen.
        let _ = app.object("NormalTemplate").and_then(|shared| shared.set("Saved", true));
    }
    let mut is_used = is_shared || app.object(program.documents()).and_then(|all| all.number("Count")).unwrap_or(1) > 0;
    if program == Program::PowerPoint {
        // It is there only once, so what a person opens comes here too: a second one brings it, then the window shows, then
        // the document is open.
        for _ in 0..50 {
            if is_used || running(program.file()).len() < 2 {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        is_used |= app.number("Visible").unwrap_or(1) != 0;
    }
    let _ = match program {
        // A person opened something in it. It shall ask them again before their work is lost.
        Program::Word if is_used => app.set("DisplayAlerts", -1),
        Program::Excel if is_used => app.set("DisplayAlerts", true).and_then(|()| app.set("EnableEvents", true)),
        Program::PowerPoint if is_used => Ok(()),
        Program::Word => app.call("Quit", given![0]),
        Program::Excel | Program::PowerPoint => app.call("Quit", Vec::new()),
    };
    done
}

/// Macros do not run, whatever the settings of the program say.
const NO_MACROS: i32 = 3;

fn word(app: &Object, input: &str, to: To, output: &str) -> Asked<Vec<Lost>> {
    app.set("DisplayAlerts", 0)?;
    app.set("AutomationSecurity", NO_MACROS)?;
    let (read_only, any_kind) = (true, 0);
    let mut how = given![input, false, read_only, false, NO_PASSWORD, NO_PASSWORD, false, NO_PASSWORD, NO_PASSWORD, any_kind];
    // Encoding, seen, repair, direction, and no question about the letters.
    how.extend([none(), false.into(), false.into(), none(), true.into()]);
    let document = app.object("Documents")?.make("Open", how)?;
    let done = write_text(&document, to, output);
    document.call("Close", given![0])?;
    done
}

fn write_text(document: &Object, to: To, output: &str) -> Asked<Vec<Lost>> {
    let mut lost = Vec::new();
    if to == To::Pdf {
        let count = |what| document.object(what).and_then(|all| all.number("Count")).unwrap_or(0);
        lost.extend((count("Comments") > 0).then_some(Lost::Comments));
        lost.extend((count("Revisions") > 0).then_some(Lost::Marks));
        let (pdf, for_print, whole, content, headings) = (17, 0, 0, 0, 1);
        // Then: with what it says of itself, its rights, marks of its headings, what screen readers need, missing letters as pictures, no PDF/A.
        document.call(
            "ExportAsFixedFormat",
            given![output, pdf, false, for_print, whole, 1, 1, content, true, true, headings, true, true, false],
        )?;
    } else {
        lost.extend(document.truth("HasVBProject").unwrap_or(false).then_some(Lost::Macros));
        let kind = if to == To::Usual { 16 } else { 23 };
        document.call("SaveAs2", given![output, kind, false, "", false])?;
    }
    Ok(lost)
}

fn excel(app: &Object, input: &str, to: To, output: &str) -> Asked<Done> {
    app.set("DisplayAlerts", false)?;
    app.set("AutomationSecurity", NO_MACROS)?;
    app.set("EnableEvents", false)?;
    let (links_as_they_are, read_only) = (0, true);
    let mut how = given![input, links_as_they_are, read_only];
    how.push(none());
    how.extend(given![NO_PASSWORD, NO_PASSWORD, true]);
    let book = app.object("Workbooks")?.make("Open", how)?;
    let done = write_book(&book, to, output);
    book.call("Close", given![false])?;
    done
}

fn names_of_sheets(book: &Object) -> Asked<Vec<String>> {
    let sheets = book.object("Sheets")?;
    (1..=sheets.number("Count")?).map(|number| sheets.make("Item", given![number])?.text("Name")).collect()
}

fn write_book(book: &Object, to: To, output: &str) -> Asked<Done> {
    let Done { mut lost, mut sheets } = Done::default();
    if to == To::Pdf {
        let (pdf, for_print) = (0, 0);
        book.call("ExportAsFixedFormat", given![pdf, output, for_print, true, false])?;
    } else {
        lost.extend(book.truth("HasVBProject").unwrap_or(false).then_some(Lost::Macros));
        if to == To::Open {
            sheets = names_of_sheets(book)?;
        }
        let kind = if to == To::Usual { 51 } else { 60 };
        book.call("SaveAs", given![output, kind])?;
    }
    Ok(Done { lost, sheets })
}

fn power_point(app: &Object, input: &str, to: To, output: &str) -> Asked<Vec<Lost>> {
    let [alerts, security] = [app.number("DisplayAlerts")?, app.number("AutomationSecurity")?];
    app.set("DisplayAlerts", 1)?;
    app.set("AutomationSecurity", NO_MACROS)?;
    let opened = open_show(app, input);
    // Somebody may be working in it.
    app.set("DisplayAlerts", alerts)?;
    app.set("AutomationSecurity", security)?;
    let show = opened?;
    let mut lost = Vec::new();
    if to == To::Pdf {
        lost.extend(has_notes(&show).unwrap_or(false).then_some(Lost::Notes));
    } else {
        lost.extend(show.truth("HasVBProject").unwrap_or(false).then_some(Lost::Macros));
    }
    let kind = match to {
        To::Pdf => 32,
        To::Usual => 24,
        To::Open => 35,
    };
    let done = show.call("SaveAs", given![output, kind, 0]);
    show.call("Close", Vec::new())?;
    done.map(|()| lost)
}

fn open_show(app: &Object, input: &str) -> Asked<Object> {
    const YES: i32 = -1;
    const NO: i32 = 0;
    // It takes a password only behind the name.
    let name = format!("{input}::{NO_PASSWORD}::");
    app.object("Presentations")?.make("Open", given![name.as_str(), YES, NO, NO])
}

fn has_notes(show: &Object) -> Asked<bool> {
    let slides = show.object("Slides")?;
    for number in 1..=slides.number("Count")? {
        let slide = slides.make("Item", given![number])?;
        if slide.number("HasNotesPage")? == 0 {
            continue;
        }
        let places = slide.object("NotesPage")?.object("Shapes")?.object("Placeholders")?;
        for place in 1..=places.number("Count")? {
            let shape = places.make("Item", given![place])?;
            const BODY: i32 = 2;
            let is_body = shape.object("PlaceholderFormat")?.number("Type")? == BODY;
            if is_body && shape.object("TextFrame")?.number("HasText")? != 0 {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
