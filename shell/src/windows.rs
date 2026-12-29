//! The calls to Windows.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::Arc;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_NOTIFY_ENUM_DIR, ERROR_OPERATION_ABORTED, WAIT_FAILED, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
    ReadDirectoryChangesW,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    SetEvent, WaitForMultipleObjects,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::decide::Signals;

/// Something threads can wait for. Once it rang, it goes on ringing.
pub struct Bell(OwnedHandle);

impl Bell {
    pub fn new() -> io::Result<Self> {
        // SAFETY: a new handle that nobody else has, checked before it is taken over.
        unsafe {
            let handle = CreateEventW(null(), 1, 0, null());
            if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(Self(OwnedHandle::from_raw_handle(handle))) }
        }
    }

    pub fn ring(&self) {
        // SAFETY: the handle is open as long as `self` lives.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }
}

/// A folder whose files, and those of the folders in it, are watched for new names.
pub struct Folder {
    handle: File,
    /// Windows writes here while a wait is under way, and remembers as much as fits in while there is none.
    buffer: Vec<u32>,
    /// What Windows needs to know of the wait. It must stay where it is until the wait is over.
    wait: Box<OVERLAPPED>,
    is_waiting: bool,
    answer: Bell,
    end: Arc<Bell>,
}

// SAFETY: the pointers in `wait` are written by Windows alone; no thread keeps anything of its own in there.
unsafe impl Send for Folder {}

pub enum Heard {
    /// Old and new names, seen from the folder.
    Names(Vec<Name>),
    /// Too many came at once and some are lost.
    Missed,
}

#[derive(Debug, PartialEq)]
pub enum Name {
    Old(PathBuf),
    New(PathBuf),
}

impl Folder {
    /// From here on no new name is lost, also before the first call of `listen`. The bell `end` ends every wait.
    pub fn open(path: &Path, end: Arc<Bell>) -> io::Result<Self> {
        const WORDS: usize = 64 * 1024;
        let handle = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED)
            .open(path)?;
        let (wait, answer) = (Box::new(OVERLAPPED::default()), Bell::new()?);
        let mut folder = Self { handle, buffer: vec![0; WORDS], wait, is_waiting: false, answer, end };
        folder.begin()?;
        Ok(folder)
    }

    fn begin(&mut self) -> io::Result<()> {
        *self.wait = OVERLAPPED { hEvent: self.answer.0.as_raw_handle(), ..OVERLAPPED::default() };
        // SAFETY: the buffer is aligned to four bytes and as long as said. It and `wait` stay in place and untouched until
        // Windows is done with them: `listen` reads them after the answer, `drop` ends the wait first.
        let begun = unsafe {
            ReadDirectoryChangesW(
                self.handle.as_raw_handle(),
                self.buffer.as_mut_ptr().cast(),
                size_of_val(&self.buffer[..]) as u32,
                1,
                FILE_NOTIFY_CHANGE_FILE_NAME,
                std::ptr::null_mut(),
                &mut *self.wait,
                None,
            )
        };
        if begun == 0 {
            return Err(io::Error::last_os_error());
        }
        self.is_waiting = true;
        Ok(())
    }

    /// Waits for the next new names. It fails when the bell rang and when the folder goes away.
    pub fn listen(&mut self) -> io::Result<Heard> {
        loop {
            if !self.is_waiting {
                self.begin()?;
            }
            let bells = [self.end.0.as_raw_handle(), self.answer.0.as_raw_handle()];
            // SAFETY: both handles are open as long as `self` lives.
            match unsafe { WaitForMultipleObjects(bells.len() as u32, bells.as_ptr(), 0, INFINITE) } {
                WAIT_OBJECT_0 => return Err(io::ErrorKind::Interrupted.into()),
                WAIT_FAILED => return Err(io::Error::last_os_error()),
                _ => {}
            }
            let answer = self.finish();
            let heard = match answer {
                Ok(0) => Heard::Missed,
                Ok(bytes) => Heard::Names(names(&self.buffer[..bytes.div_ceil(size_of::<u32>()).min(self.buffer.len())])),
                Err(error) => match error.raw_os_error().map(|code| code as u32) {
                    Some(ERROR_NOTIFY_ENUM_DIR) => Heard::Missed,
                    // The thread that began this wait has ended, and its wait with it. Windows still remembers the names.
                    Some(ERROR_OPERATION_ABORTED) => continue,
                    _ => return Err(error),
                },
            };
            return Ok(heard);
        }
    }

    /// Waits until Windows is done with the buffer, and tells how many bytes it wrote.
    fn finish(&mut self) -> io::Result<usize> {
        let mut bytes = 0;
        // SAFETY: `wait` belongs to a wait that was begun on this handle.
        let done = unsafe { GetOverlappedResult(self.handle.as_raw_handle(), &*self.wait, &mut bytes, 1) };
        self.is_waiting = false;
        if done == 0 { Err(io::Error::last_os_error()) } else { Ok(bytes as usize) }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if self.is_waiting {
            // SAFETY: as in `finish`, which then waits for the end of what is cancelled here.
            unsafe { CancelIoEx(self.handle.as_raw_handle(), &*self.wait) };
            let _ = self.finish();
        }
    }
}

/// Reads entries of four-byte words: the way to the next one, what happened, the length of the name, the name.
fn names(words: &[u32]) -> Vec<Name> {
    let mut names = Vec::new();
    let mut entry = words;
    while let [next, action, length, name @ ..] = entry {
        let letters = name.iter().flat_map(|word| [*word as u16, (*word >> 16) as u16]).take(*length as usize / 2);
        let path = PathBuf::from(OsString::from_wide(&letters.collect::<Vec<_>>()));
        match *action {
            FILE_ACTION_RENAMED_OLD_NAME => names.push(Name::Old(path)),
            FILE_ACTION_RENAMED_NEW_NAME => names.push(Name::New(path)),
            _ => {}
        }
        match entry.get(*next as usize / size_of::<u32>()..) {
            Some(rest) if *next > 0 => entry = rest,
            _ => break,
        }
    }
    names
}

pub fn is_remote_drive(letter: u8) -> bool {
    const REMOTE: u32 = 4;
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: the text ends with a zero.
    unsafe { GetDriveTypeW(root.as_ptr()) == REMOTE }
}

/// Who works at the computer right now.
pub fn signals() -> Signals {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: the structure carries its own size, as the call asks.
    let since_input_ms =
        unsafe { if GetLastInputInfo(&mut last) != 0 { GetTickCount().wrapping_sub(last.dwTime) } else { u32::MAX } };
    let is_explorer = |program: PathBuf| program.file_name().is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"));
    Signals { explorer_in_front: front_program().is_some_and(is_explorer), since_input_ms, renames_lately: 1 }
}

fn front_program() -> Option<PathBuf> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: every pointer is to a value that outlives its call, `length` says how long the text may be, and the process
    // handle is closed once.
    let read = unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), &mut id);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return None;
        }
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut length);
        CloseHandle(process);
        read
    };
    (read != 0).then(|| OsString::from_wide(&path[..length as usize]).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(action: u32, name: &str, is_last: bool) -> Vec<u32> {
        let mut letters: Vec<u16> = name.encode_utf16().collect();
        let length = letters.len() as u32 * 2;
        letters.resize(letters.len().next_multiple_of(2), 0);
        let mut words = vec![0, action, length];
        words.extend(letters.chunks(2).map(|pair| u32::from(pair[0]) | u32::from(pair[1]) << 16));
        words[0] = if is_last { 0 } else { words.len() as u32 * 4 };
        words
    }

    #[test]
    fn a_new_name_between_opening_and_listening_is_heard() {
        let place = std::env::temp_dir().join(format!("shell-early-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        let end = Arc::new(Bell::new().unwrap());
        for turn in 0..20 {
            let (old, new) = (format!("{turn}.png"), format!("{turn}.jpg"));
            std::fs::write(place.join(&old), "").unwrap();
            let mut folder = Folder::open(&place, end.clone()).unwrap();
            std::fs::rename(place.join(&old), place.join(&new)).unwrap();
            let Heard::Names(names) = folder.listen().unwrap() else { panic!("missed") };
            assert_eq!(names, [Name::Old(old.into()), Name::New(new.into())]);
        }
        let opened = std::thread::spawn({
            let (place, end) = (place.clone(), end.clone());
            move || Folder::open(&place, end).unwrap()
        });
        let mut folder = opened.join().unwrap();
        std::fs::rename(place.join("0.jpg"), place.join("0.png")).unwrap();
        assert!(matches!(folder.listen(), Ok(Heard::Names(names)) if names.len() == 2), "the thread that opened it is gone");
        end.ring();
        assert!(folder.listen().is_err());
        std::fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn names_are_read_in_order() {
        let words = [entry(4, "çiçek.heic", false), entry(1, "new", false), entry(5, r"a\b.jpg", true)].concat();
        assert_eq!(names(&words), [Name::Old("çiçek.heic".into()), Name::New(r"a\b.jpg".into())]);
    }

    #[test]
    fn a_broken_answer_ends_early() {
        let whole = entry(4, "photo.heic", true);
        for end in 0..whole.len() {
            assert!(names(&whole[..end]).len() <= 1);
        }
        let mut far = whole;
        far[0] = u32::MAX;
        assert_eq!(names(&far).len(), 1);
    }
}
