//! What somebody copied. The clipboard is only ever read: nothing here writes to it.

use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::time::Duration;
use std::{io, slice, thread};

use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EnumClipboardFormats, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

/// One way to hold what was copied. A program puts the same thing there in several.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Png,
    Jpeg,
    /// The dots of a picture behind a head that says how they are written.
    Dib,
    /// The same with a head that can also tell of see-through places and of a colour profile.
    DibV5,
    /// The names of files.
    Files,
    /// Two bytes for a letter, and a zero at the end.
    Text,
    /// A part of a web page, with a head that says where it begins.
    Page,
    /// Rich text.
    Rich,
}

/// The names of the forms. Those of Windows itself have a number, the others get one while Windows runs.
const NAMES: [(&str, Option<u32>, Form); 10] = [
    ("PNG", None, Form::Png),
    ("image/png", None, Form::Png),
    ("JFIF", None, Form::Jpeg),
    ("image/jpeg", None, Form::Jpeg),
    ("CF_DIB", Some(8), Form::Dib),
    ("CF_DIBV5", Some(17), Form::DibV5),
    ("CF_HDROP", Some(15), Form::Files),
    ("CF_UNICODETEXT", Some(13), Form::Text),
    ("HTML Format", None, Form::Page),
    ("Rich Text Format", None, Form::Rich),
];

impl Form {
    pub fn named(name: &str) -> Option<Self> {
        NAMES.iter().find(|(known, ..)| known.eq_ignore_ascii_case(name.trim())).map(|&(.., form)| form)
    }
}

pub trait Clipboard {
    /// Those that a program put there itself come first, in its order. Windows makes others of them, which can lack something.
    fn forms(&self) -> Vec<Form>;
    fn read(&self, form: Form) -> io::Result<Vec<u8>>;
}

/// A clipboard that is only bytes.
#[derive(Default)]
pub struct Held(pub Vec<(Form, Vec<u8>)>);

impl Clipboard for Held {
    fn forms(&self) -> Vec<Form> {
        self.0.iter().map(|&(form, _)| form).collect()
    }

    fn read(&self, form: Form) -> io::Result<Vec<u8>> {
        self.0.iter().find(|(held, _)| *held == form).map(|(_, bytes)| bytes.clone()).ok_or(io::ErrorKind::NotFound.into())
    }
}

/// The clipboard of Windows. No other program gets at it as long as this is there.
pub struct Open(());

impl Open {
    /// Other programs hold it for a moment, above all those that keep a history of it.
    pub fn wait() -> io::Result<Self> {
        const TRIES: usize = 40;
        const PAUSE: Duration = Duration::from_millis(50);
        for _ in 1..TRIES {
            if let Ok(open) = Self::now() {
                return Ok(open);
            }
            thread::sleep(PAUSE);
        }
        Self::now()
    }

    fn now() -> io::Result<Self> {
        // SAFETY: without a window it is opened for this thread alone, and closed when this goes.
        if unsafe { OpenClipboard(null_mut()) } == 0 { Err(io::Error::last_os_error()) } else { Ok(Self(())) }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: it is open as long as this is there.
        unsafe { CloseClipboard() };
    }
}

impl Clipboard for Open {
    fn forms(&self) -> Vec<Form> {
        let mut last = 0;
        let numbers = std::iter::from_fn(|| {
            // SAFETY: it is open, and takes the number it gave before, or 0 to begin.
            last = unsafe { EnumClipboardFormats(last) };
            (last != 0).then_some(last)
        });
        numbers.filter_map(|number| NAMES.iter().find(|name| numbered(name) == number)).map(|&(.., form)| form).collect()
    }

    fn read(&self, form: Form) -> io::Result<Vec<u8>> {
        // SAFETY: a number without its form there is answered with no handle.
        let handles = NAMES.iter().filter(|(.., of)| *of == form).map(|name| unsafe { GetClipboardData(numbered(name)) });
        let mut failed = io::ErrorKind::NotFound.into();
        for handle in handles {
            if !handle.is_null() {
                return copied(handle);
            }
            failed = io::Error::last_os_error();
        }
        Err(failed)
    }
}

/// A look at the clipboard that leaves it to others. It is opened only to read, and only if it is free at once.
pub struct Glance;

impl Clipboard for Glance {
    fn forms(&self) -> Vec<Form> {
        // SAFETY: it takes a number and only tells whether something is there.
        let is_there = |name: &&_| unsafe { IsClipboardFormatAvailable(numbered(name)) } != 0;
        NAMES.iter().filter(is_there).map(|&(.., form)| form).collect()
    }

    fn read(&self, form: Form) -> io::Result<Vec<u8>> {
        Open::now()?.read(form)
    }
}

fn numbered((name, number, _): &(&str, Option<u32>, Form)) -> u32 {
    number.unwrap_or_else(|| {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the name ends with a zero. A name that is known already keeps its number.
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    })
}

/// What lies in memory that Windows moves about.
fn copied(handle: *mut c_void) -> io::Result<Vec<u8>> {
    // SAFETY: Windows tells the size of the block it holds in place until `GlobalUnlock`, and nobody changes it while the
    // clipboard is open. A handle that is none has no place.
    unsafe {
        let from = GlobalLock(handle);
        if from.is_null() {
            return Err(io::Error::last_os_error());
        }
        let size = GlobalSize(handle);
        let mut bytes = Vec::new();
        let has_room = bytes.try_reserve_exact(size).is_ok();
        if has_room {
            bytes.extend_from_slice(slice::from_raw_parts(from.cast::<u8>(), size));
        }
        GlobalUnlock(handle);
        if has_room { Ok(bytes) } else { Err(io::ErrorKind::OutOfMemory.into()) }
    }
}

/// The files that `Form::Files` names.
pub fn files(list: &[u8]) -> Vec<PathBuf> {
    const IS_WIDE: usize = 16;
    let number = |at: usize| Some(u32::from_le_bytes(list.get(at..at + 4)?.try_into().ok()?));
    let Some((from, is_wide)) = number(0).zip(number(IS_WIDE)) else { return Vec::new() };
    let names = list.get(from as usize..).unwrap_or_default();
    if is_wide == 0 {
        let names = names.split(|&byte| byte == 0).take_while(|name| !name.is_empty());
        return names.map(|name| String::from_utf8_lossy(name).into_owned().into()).collect();
    }
    let names: Vec<u16> = names.as_chunks().0.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    let names = names.split(|&unit| unit == 0).take_while(|name| !name.is_empty());
    names.map(|name| OsString::from_wide(name).into()).collect()
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc};

    use super::*;

    fn list(is_wide: bool, names: &[u8]) -> Vec<u8> {
        [&20_u32.to_le_bytes()[..], &[0; 12], &u32::from(is_wide).to_le_bytes(), names].concat()
    }

    #[test]
    fn copied_files_are_named() {
        let names = "D:/İğdır ışık/照片 1.heic\0D:/b.png\0\0D:/behind the end.png\0";
        let wide: Vec<u8> = names.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let expected = [PathBuf::from("D:/İğdır ışık/照片 1.heic"), "D:/b.png".into()];
        assert_eq!(files(&list(true, &wide)), expected);
        assert_eq!(files(&list(false, b"D:/a.heic\0D:/b.png\0\0")), [PathBuf::from("D:/a.heic"), "D:/b.png".into()]);
    }

    #[test]
    fn a_broken_list_names_nothing() {
        let far = [&u32::MAX.to_le_bytes()[..], &[1; 40]].concat();
        for broken in [&[][..], &[20, 0, 0, 0], &list(true, &[]), &list(true, &[0, 0]), &far] {
            assert!(files(broken).is_empty(), "{broken:?}");
        }
        assert_eq!(files(&list(true, &[b'a', 0, b'b'])), [PathBuf::from("a")]);
    }

    #[test]
    fn a_block_of_windows_is_copied_and_let_go() {
        // SAFETY: the block is made here, written within its size and freed once.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, 5);
            GlobalLock(block).cast::<[u8; 5]>().write(*b"bytes");
            GlobalUnlock(block);
            assert_eq!(copied(block).unwrap()[..5], *b"bytes");
            assert!(GlobalFree(block).is_null(), "it was still held");
        }
        assert!(copied(null_mut()).is_err());
    }

    #[test]
    fn a_held_clipboard_gives_what_it_holds() {
        let held = Held(vec![(Form::Text, b"a\0".to_vec()), (Form::Png, vec![1])]);
        assert_eq!(held.forms(), [Form::Text, Form::Png]);
        assert_eq!(held.read(Form::Png).unwrap(), [1]);
        assert!(held.read(Form::Dib).is_err());
        assert_eq!(["PNG", "cf_dibv5", " HTML Format "].map(Form::named), [Some(Form::Png), Some(Form::DibV5), Some(Form::Page)]);
        assert_eq!(Form::named("Ole Private Data"), None);
    }
}
