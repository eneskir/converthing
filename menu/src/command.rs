//! The entries themselves and those behind them, as the file explorer asks for them.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use tether::clipboard::Glance;
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, S_FALSE, S_OK};
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx, IServiceProvider};
use windows::Win32::System::Ole::{IObjectWithSite, IObjectWithSite_Impl};
use windows::Win32::UI::Shell::{
    ECF_DEFAULT, ECF_HASSUBCOMMANDS, ECF_SEPARATORBEFORE, ECS_ENABLED, ECS_HIDDEN, IEnumExplorerCommand,
    IEnumExplorerCommand_Impl, IExplorerCommand, IExplorerCommand_Impl, IFolderView, IShellItem, IShellItemArray, SHStrDupW,
    SIGDN, SIGDN_FILESYSPATH, SIGDN_PARENTRELATIVEPARSING,
};
use windows_core::{BOOL, GUID, HRESULT, HSTRING, IUnknown, Interface, PWSTR, Ref, Result, implement};

use crate::choice::{Choice, of_copied};
use crate::errand::{self, Errand};
use crate::words::{ending, words};

/// Counts what Windows holds of this menu, which must not be unloaded before all is given back.
pub struct Held;

static HELD: AtomicUsize = AtomicUsize::new(0);

impl Held {
    pub fn new() -> Self {
        Self::lock(true);
        Self
    }

    pub fn lock(is_locked: bool) {
        if is_locked {
            HELD.fetch_add(1, Ordering::SeqCst)
        } else {
            HELD.fetch_sub(1, Ordering::SeqCst)
        };
    }

    pub fn is_any() -> bool {
        HELD.load(Ordering::SeqCst) > 0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        Self::lock(false);
    }
}

/// What an entry is there for.
enum Task {
    /// It holds what can be made of the marked files.
    Files,
    /// It holds what can be pasted into the folder that is open. The function tells the endings.
    Folder(fn() -> Vec<&'static str>),
    Do(Errand),
}

#[implement(IExplorerCommand, IObjectWithSite)]
pub struct Command {
    title: String,
    task: Task,
    is_first_of_its_kind: bool,
    /// What the files can become that Windows last asked about. It asks for the state before it asks what is inside.
    choice: Mutex<Choice>,
    /// Where the menu was opened. Windows gives it, and takes it back at the end.
    site: Mutex<Option<IUnknown>>,
    _held: Held,
}

impl Command {
    pub fn menu() -> Self {
        Self::new("Converthing".to_owned(), Task::Files, false)
    }

    pub fn paste_menu() -> Self {
        Self::pasting(|| of_copied(&Glance))
    }

    fn pasting(endings: fn() -> Vec<&'static str>) -> Self {
        Self::new("Converthing".to_owned(), Task::Folder(endings), false)
    }

    fn new(title: String, task: Task, is_first_of_its_kind: bool) -> Self {
        Self { title, task, is_first_of_its_kind, choice: Mutex::default(), site: Mutex::default(), _held: Held::new() }
    }

    fn site(&self) -> MutexGuard<'_, Option<IUnknown>> {
        self.site.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The folder that is open where the menu was asked for.
    fn folder(&self) -> Result<String> {
        let site = self.site().clone().ok_or(E_FAIL)?;
        let services: IServiceProvider = site.cast()?;
        // The view of a folder is found under the number of its own interface.
        // SAFETY: Windows answers with what is asked for or with an error.
        let folder: IShellItem = unsafe { services.QueryService::<IFolderView>(&IFolderView::IID)?.GetFolder()? };
        name(&folder, SIGDN_FILESYSPATH)
    }

    fn pastes(endings: &[&'static str], folder: &str) -> Vec<IExplorerCommand> {
        let words = words();
        let [before, after] = words.paste;
        let made = endings.iter().map(|&to| {
            let (title, named) = match to {
                "txt" => (words.paste_text.to_owned(), words.text),
                to => (format!("{before}{}{after}", ending(to)), words.picture),
            };
            Self::new(title, Task::Do(Errand::Paste { to, named, folder: folder.to_owned() }), false)
        });
        made.map(Into::into).collect()
    }

    fn inside(choice: &Choice) -> Vec<IExplorerCommand> {
        let words = words();
        let kinds = choice.becomes.iter().map(|to| Self::new(ending(to), Task::Do(Errand::To(to)), false));
        let smaller = choice.can_shrink.then(|| Self::new(words.smaller.to_owned(), Task::Do(Errand::Smaller), true));
        let traces = choice.can_tell.then(|| Self::new(words.traces.to_owned(), Task::Do(Errand::Traces), true));
        let open = Self::new(words.open.to_owned(), Task::Do(Errand::Open), traces.is_none());
        kinds.chain(smaller).chain(traces).chain([open]).map(Into::into).collect()
    }
}

/// A text that Windows gives back itself.
fn given(text: &str) -> Result<PWSTR> {
    // SAFETY: the text ends with a zero and is copied before this returns.
    unsafe { SHStrDupW(&HSTRING::from(text)) }
}

fn names(items: &IShellItemArray, form: SIGDN) -> impl Iterator<Item = Result<String>> {
    // SAFETY: the array is alive for as long as it is borrowed.
    let count = unsafe { items.GetCount() }.unwrap_or(0);
    (0..count).map(move |place| name(&unsafe { items.GetItemAt(place) }?, form))
}

fn name(item: &IShellItem, form: SIGDN) -> Result<String> {
    // SAFETY: the text is given back once, after it was copied.
    unsafe {
        let text = item.GetDisplayName(form)?;
        let name = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0.cast()));
        Ok(name)
    }
}

impl IObjectWithSite_Impl for Command_Impl {
    fn SetSite(&self, site: Ref<IUnknown>) -> Result<()> {
        *self.site() = site.cloned();
        Ok(())
    }

    fn GetSite(&self, wanted: *const GUID, made: *mut *mut c_void) -> Result<()> {
        let site = self.site().clone().ok_or(E_FAIL)?;
        // SAFETY: Windows gives the place for the answer, and `query` writes only there.
        unsafe { site.query(wanted, made).ok() }
    }
}

impl IExplorerCommand_Impl for Command_Impl {
    fn GetTitle(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        given(&self.title)
    }

    fn GetIcon(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        if matches!(self.task, Task::Do(_)) {
            return Err(E_NOTIMPL.into());
        }
        given(&format!("{},0", errand::program()?.display()))
    }

    fn GetToolTip(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(GUID::zeroed())
    }

    fn GetState(&self, items: Ref<IShellItemArray>, _: BOOL) -> Result<u32> {
        match self.task {
            Task::Files => {}
            Task::Folder(endings) => {
                let is_there = self.folder().is_ok() && !endings().is_empty();
                return Ok(if is_there { ECS_ENABLED } else { ECS_HIDDEN }.0 as u32);
            }
            Task::Do(_) => return Ok(ECS_ENABLED.0 as u32),
        }
        // A name that cannot be told stands for a file the converter does not know.
        let choice =
            items.as_ref().map(|items| Choice::of(names(items, SIGDN_PARENTRELATIVEPARSING).map(Result::unwrap_or_default)));
        let choice = choice.unwrap_or_default();
        let state = if choice.is_empty() { ECS_HIDDEN } else { ECS_ENABLED };
        *self.choice.lock().unwrap_or_else(PoisonError::into_inner) = choice;
        Ok(state.0 as u32)
    }

    fn Invoke(&self, items: Ref<IShellItemArray>, _: Ref<IBindCtx>) -> Result<()> {
        let Task::Do(errand) = &self.task else { return Ok(()) };
        if matches!(errand, Errand::Paste { .. }) {
            return errand.start(&[]);
        }
        let Some(items) = items.as_ref() else { return Ok(()) };
        errand.start(&names(items, SIGDN_FILESYSPATH).collect::<Result<Vec<_>>>()?)
    }

    fn GetFlags(&self) -> Result<u32> {
        let flags = match self.task {
            Task::Files | Task::Folder(_) => ECF_HASSUBCOMMANDS,
            Task::Do(_) if self.is_first_of_its_kind => ECF_SEPARATORBEFORE,
            Task::Do(_) => ECF_DEFAULT,
        };
        Ok(flags.0 as u32)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        let inside = match self.task {
            Task::Files => Command::inside(&self.choice.lock().unwrap_or_else(PoisonError::into_inner)),
            Task::Folder(endings) => {
                let folder = self.folder()?;
                Command::pastes(&endings(), &folder)
            }
            Task::Do(_) => return Err(E_NOTIMPL.into()),
        };
        Ok(Row { commands: inside, next: AtomicUsize::new(0), _held: Held::new() }.into())
    }
}

#[implement(IEnumExplorerCommand)]
struct Row {
    commands: Vec<IExplorerCommand>,
    next: AtomicUsize,
    _held: Held,
}

impl IEnumExplorerCommand_Impl for Row_Impl {
    fn Next(&self, count: u32, places: *mut Option<IExplorerCommand>, fetched: *mut u32) -> HRESULT {
        let from = self.next.load(Ordering::SeqCst);
        let mut given = 0;
        for (place, command) in self.commands.iter().skip(from).take(count as usize).enumerate() {
            // SAFETY: Windows gives as many places as it asks for, and nothing stands in them yet.
            unsafe { places.add(place).write(Some(command.clone())) };
            given += 1;
        }
        self.next.store(from + given, Ordering::SeqCst);
        if !fetched.is_null() {
            // SAFETY: the place is there, as was just seen.
            unsafe { *fetched = given as u32 };
        }
        if given == count as usize { S_OK } else { S_FALSE }
    }

    fn Skip(&self, count: u32) -> Result<()> {
        self.next.fetch_add(count as usize, Ordering::SeqCst);
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        self.next.store(0, Ordering::SeqCst);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumExplorerCommand> {
        let next = AtomicUsize::new(self.next.load(Ordering::SeqCst));
        Ok(Row { commands: self.commands.clone(), next, _held: Held::new() }.into())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, non_snake_case)]
mod tests {
    use std::path::Path;

    use windows::Win32::Foundation::{E_NOINTERFACE, POINT};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, IServiceProvider_Impl};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{_SVGIO, IFolderView_Impl, SHCreateItemFromParsingName};
    use windows_core::IUnknownImpl;

    use super::*;

    /// A window of the file explorer in which a folder is open.
    #[implement(IServiceProvider, IFolderView)]
    struct Window(HSTRING);

    impl IServiceProvider_Impl for Window_Impl {
        fn QueryService(&self, service: *const GUID, wanted: *const GUID, made: *mut *mut c_void) -> Result<()> {
            assert_eq!(unsafe { *service }, IFolderView::IID);
            let view: IFolderView = self.to_interface();
            unsafe { view.query(wanted, made).ok() }
        }
    }

    impl IFolderView_Impl for Window_Impl {
        fn GetFolder(&self, wanted: *const GUID, made: *mut *mut c_void) -> Result<()> {
            unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&self.0, None)?.query(wanted, made).ok() }
        }
        fn GetCurrentViewMode(&self) -> Result<u32> {
            Err(E_NOINTERFACE.into())
        }
        fn SetCurrentViewMode(&self, _: u32) -> Result<()> {
            Err(E_NOINTERFACE.into())
        }
        fn Item(&self, _: i32) -> Result<*mut ITEMIDLIST> {
            Err(E_NOINTERFACE.into())
        }
        fn ItemCount(&self, _: &_SVGIO) -> Result<i32> {
            Err(E_NOINTERFACE.into())
        }
        fn Items(&self, _: &_SVGIO, _: *const GUID, _: *mut *mut c_void) -> Result<()> {
            Err(E_NOINTERFACE.into())
        }
        fn GetSelectionMarkedItem(&self) -> Result<i32> {
            Err(E_NOINTERFACE.into())
        }
        fn GetFocusedItem(&self) -> Result<i32> {
            Err(E_NOINTERFACE.into())
        }
        fn GetItemPosition(&self, _: *const ITEMIDLIST) -> Result<POINT> {
            Err(E_NOINTERFACE.into())
        }
        fn GetSpacing(&self, _: *mut POINT) -> Result<()> {
            Err(E_NOINTERFACE.into())
        }
        fn GetDefaultSpacing(&self) -> Result<POINT> {
            Err(E_NOINTERFACE.into())
        }
        fn GetAutoArrange(&self) -> Result<()> {
            Err(E_NOINTERFACE.into())
        }
        fn SelectItem(&self, _: i32, _: u32) -> Result<()> {
            Err(E_NOINTERFACE.into())
        }
        fn SelectAndPositionItems(&self, _: u32, _: *const *const ITEMIDLIST, _: *const POINT, _: u32) -> Result<()> {
            Err(E_NOINTERFACE.into())
        }
    }

    fn state(menu: &IExplorerCommand) -> u32 {
        unsafe { menu.GetState(None, false) }.unwrap()
    }

    fn put(menu: &IExplorerCommand, folder: &Path) {
        let window: IUnknown = Window(HSTRING::from(folder)).into();
        unsafe { menu.cast::<IObjectWithSite>().unwrap().SetSite(&window) }.unwrap();
    }

    #[test]
    fn an_open_folder_gets_what_was_copied() {
        // SAFETY: this thread belongs to the test.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
        let folder = std::env::temp_dir().join(format!("converthing-İğdır ışık-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let hidden = ECS_HIDDEN.0 as u32;

        let empty: IExplorerCommand = Command::pasting(Vec::new).into();
        put(&empty, &folder);
        assert_eq!(state(&empty), hidden, "nothing was copied");

        let menu: IExplorerCommand = Command::pasting(|| vec!["jpg", "png", "txt"]).into();
        assert_eq!(state(&menu), hidden, "no folder is open");
        put(&menu, Path::new("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"));
        assert_eq!(state(&menu), hidden, "«This PC» is no folder");
        put(&menu, &folder);
        assert_eq!((state(&menu), unsafe { menu.GetFlags() }.unwrap()), (ECS_ENABLED.0 as u32, ECF_HASSUBCOMMANDS.0 as u32));
        let mut places = [const { None }; 4];
        let mut fetched = 0;
        let _ = unsafe { menu.EnumSubCommands().unwrap().Next(&mut places, Some(&mut fetched)) };
        assert_eq!(fetched, 3);

        let path = folder.to_str().unwrap();
        let made = Command::pastes(&["jpg", "txt"], path);
        let words = words();
        let told = |place: usize| unsafe {
            let title = made[place].GetTitle(None).unwrap();
            let text = title.to_string().unwrap();
            CoTaskMemFree(Some(title.0.cast()));
            text
        };
        assert_eq!([told(0), told(1)], [format!("{}JPG{}", words.paste[0], words.paste[1]), words.paste_text.to_owned()]);
        let errand = Errand::Paste { to: "jpg", named: words.picture, folder: path.to_owned() };
        assert_eq!(errand.words(), ["--paste", "jpg", "--named", words.picture, path]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
