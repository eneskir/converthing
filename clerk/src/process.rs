//! The program behind the object: which one it is, whether it still works, and how it is ended when it hangs.

use std::io;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, ReleaseMutex, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible, SW_HIDE, ShowWindowAsync,
};
use windows::core::{BOOL, w};

use tether::Tie;

/// Held by one thread of all that want Office, also those of another Converthing.
pub struct Turn(HANDLE);

impl Turn {
    /// None when it was not free for so long.
    pub fn wait(patience: Duration) -> io::Result<Option<Self>> {
        // SAFETY: the name is a constant, and the handle is closed here or by `Turn`.
        unsafe {
            let turn = CreateMutexW(None, false, w!("Converthing.Office"))?;
            // One that ended without giving it back has left nothing behind that matters here.
            if [WAIT_OBJECT_0, WAIT_ABANDONED].contains(&WaitForSingleObject(turn, patience.as_millis() as u32)) {
                return Ok(Some(Self(turn)));
            }
            let _ = CloseHandle(turn);
            Ok(None)
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: a handle does not go to another thread, so this one holds it.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// A program that runs, and whether Windows started it because another one asked for it, and not a person.
#[derive(Clone, Copy, PartialEq)]
pub struct Running {
    pub number: u32,
    pub is_asked_for: bool,
}

/// All programs that run from a file of this name.
pub fn running(file: &str) -> Vec<Running> {
    let mut all = Vec::new();
    // SAFETY: `entry` tells its own size as Windows wants it, and the list is closed at the end.
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return Vec::new() };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut is_there = Process32FirstW(list, &raw mut entry).is_ok();
        while is_there {
            let length = entry.szExeFile.iter().position(|&sign| sign == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
            all.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
            is_there = Process32NextW(list, &raw mut entry).is_ok();
        }
        let _ = CloseHandle(list);
    }
    let is_service = |number| all.iter().any(|(other, _, name)| *other == number && name.eq_ignore_ascii_case("svchost.exe"));
    let found = all.iter().filter(|(_, _, name)| name.eq_ignore_ascii_case(file));
    found.map(|&(number, parent, _)| Running { number, is_asked_for: is_service(parent) }).collect()
}

/// What a program has on the screen. Of several, the last one counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shown {
    Nothing,
    /// How far it is, in a document that takes long to write.
    Progress,
    /// A question or a message.
    Asks,
    /// Its main window, or the picture before it. This one never shows them, so a person has opened something in it.
    Works,
}

/// A program that was started here and may be ended here.
pub struct Own {
    handle: HANDLE,
    number: u32,
}

// SAFETY: Windows lets every thread use the handle of a process.
unsafe impl Send for Own {}
// SAFETY: as above; nothing is written through it.
unsafe impl Sync for Own {}

impl Own {
    pub fn of(number: u32) -> io::Result<Self> {
        let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
        // SAFETY: only asks for a handle, which `Own` closes.
        Ok(Self { handle: unsafe { OpenProcess(rights, false, number) }?, number })
    }

    /// From here on it ends with this program. Before it has started that would be too early: Windows starts another one
    /// in its place, again and again, and nobody closes these.
    pub fn tie(&self) -> io::Result<Tie> {
        tether::tie_foreign(self.handle.0)
    }

    /// How long it has kept the computer busy.
    pub fn worked(&self) -> Duration {
        let mut times = [FILETIME::default(); 4];
        let [made, gone, inside, own] = &mut times;
        // SAFETY: four times are written to four places.
        let known = unsafe { GetProcessTimes(self.handle, made, gone, inside, own) };
        let steps = |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
        if known.is_err() { Duration::ZERO } else { Duration::from_nanos((steps(times[2]) + steps(times[3])) * 100) }
    }

    /// `main` is the kind of its main window, as Windows calls it.
    pub fn shows(&self, main: &str) -> Shown {
        struct Search<'a> {
            number: u32,
            main: &'a str,
            shown: Shown,
        }
        unsafe extern "system" fn look(window: HWND, search: LPARAM) -> BOOL {
            // SAFETY: `search` is the one below, which outlives the walk; the windows are only asked.
            unsafe {
                let search = &mut *(search.0 as *mut Search);
                if owner(window) == search.number && IsWindowVisible(window).as_bool() {
                    let mut kind = [0; 64];
                    let length = GetClassNameW(window, &mut kind) as usize;
                    let shown = match &*String::from_utf16_lossy(&kind[..length]) {
                        // It went away in this moment.
                        "" => Shown::Nothing,
                        "CMsoProgressBarWindow" => Shown::Progress,
                        "MsoSplash" => Shown::Works,
                        kind if kind == search.main => Shown::Works,
                        _ => Shown::Asks,
                    };
                    search.shown = search.shown.max(shown);
                }
            }
            true.into()
        }
        let mut search = Search { number: self.number, main, shown: Shown::Nothing };
        // SAFETY: `look` is called only until this returns.
        let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut search as isize)) };
        search.shown
    }

    /// Takes all its windows from the screen.
    pub fn hide(&self) {
        unsafe extern "system" fn hide(window: HWND, number: LPARAM) -> BOOL {
            // SAFETY: the window is only asked and hidden.
            unsafe {
                if owner(window) as isize == number.0 && IsWindowVisible(window).as_bool() {
                    let _ = ShowWindowAsync(window, SW_HIDE);
                }
            }
            true.into()
        }
        // SAFETY: `hide` is called only until this returns, and gets a number.
        let _ = unsafe { EnumWindows(Some(hide), LPARAM(self.number as isize)) };
    }

    /// One that was asked to quit answers first and goes a moment later.
    pub fn is_gone_within(&self, patience: Duration) -> bool {
        // SAFETY: the handle has the right to be waited for.
        unsafe { WaitForSingleObject(self.handle, patience.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    pub fn end(&self) {
        // SAFETY: the handle has the right to do this. One that is gone already stays gone.
        let _ = unsafe { TerminateProcess(self.handle, 1) };
    }
}

/// The number of the program that has this window.
fn owner(window: HWND) -> u32 {
    let mut number = 0;
    // SAFETY: one number is written; for a window that is gone it stays 0.
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut number)) };
    number
}

impl Drop for Own {
    fn drop(&mut self) {
        // SAFETY: nobody else closes it.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}
