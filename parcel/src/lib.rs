//! Reads and writes archives with the library that Windows brings for its own `tar` and for the file explorer.

mod calls;
mod cipher;
mod older;

use std::ffi::{CStr, CString, OsStr, OsString, c_int, c_void};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::ptr::null_mut;

use calls::{Calls, calls};
pub use cipher::{Aes, Password, Refused, Secret, Sha1, Sha256, keyed_sum, stretched};
use older::spellings;
pub use older::{from_old_letters, from_wall_clock};
use windows_sys::Win32::Globalization::GetOEMCP;
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

const END: c_int = 1;
const OK: c_int = 0;
/// Something was odd, and it went on all the same.
const WARNED: c_int = -20;

const FILE: u32 = 0o100_000;
const FOLDER: u32 = 0o040_000;

#[derive(Debug)]
pub enum Fault {
    /// This Windows has no such library.
    Missing,
    /// It opens only with a password.
    Locked,
    WrongPassword,
    /// The file could not be read.
    Unread(io::Error),
    Damaged(String),
    /// It is damaged, or packed in a way that the library does not unpack rightly: of RAR it does not know every way.
    Unsure(String),
}

pub type Result<T> = std::result::Result<T, Fault>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    File,
    Folder,
    /// Points to another place.
    Link,
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// With slashes between its folders, as the archive has it.
    pub name: String,
    pub what: What,
    /// Not every archive tells it beforehand.
    pub size: Option<u64>,
    /// In seconds since 1970.
    pub changed: Option<i64>,
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn no_memory() -> Fault {
    Fault::Damaged("no memory".into())
}

/// An archive that is read or written.
struct Handle {
    calls: &'static Calls,
    archive: *mut c_void,
}

impl Handle {
    fn fault(&self) -> Fault {
        // SAFETY: the archive lives as long as `self`, and the text is copied before anything else is asked of it.
        let words = unsafe {
            let words = (self.calls.error_string)(self.archive);
            if words.is_null() { String::new() } else { CStr::from_ptr(words).to_string_lossy().into_owned() }
        };
        Fault::Damaged(words)
    }

    fn done(&self, answer: c_int) -> Result<()> {
        if answer == OK || answer == WARNED { Ok(()) } else { Err(self.fault()) }
    }
}

/// What an archive is read from: a file, several that belong together, or bytes that are opened on the way.
pub trait Source: Read + Seek + Send {}

impl<T: Read + Seek + Send> Source for T {}

/// Hands the bytes of a source to the library.
struct Feed {
    source: Box<dyn Source>,
    block: Vec<u8>,
    fault: Option<io::Error>,
}

const FATAL: c_int = -30;

impl Feed {
    const BLOCK: usize = 1 << 16;

    /// Nothing may leave a function that the library calls but its answer.
    fn answer(&mut self, ask: impl FnOnce(&mut Self) -> io::Result<u64>) -> i64 {
        let answer =
            catch_unwind(AssertUnwindSafe(|| ask(self))).unwrap_or_else(|_| Err(io::Error::other("the reader broke off")));
        answer.map(|number| number as i64).unwrap_or_else(|error| {
            self.fault = Some(error);
            i64::from(FATAL)
        })
    }

    unsafe extern "C" fn read(_: *mut c_void, feed: *mut c_void, bytes: *mut *const c_void) -> isize {
        // SAFETY: the library gives back what `Reader::open` handed it. The feed lives as long as the reader and is used by
        // nobody else during a call; its block stays as it is until the next one.
        unsafe {
            let feed = &mut *feed.cast::<Self>();
            *bytes = feed.block.as_ptr().cast();
            feed.answer(|feed| Ok(feed.source.read(&mut feed.block)? as u64)) as isize
        }
    }

    unsafe extern "C" fn seek(_: *mut c_void, feed: *mut c_void, by: i64, from: c_int) -> i64 {
        const START: c_int = 0;
        const HERE: c_int = 1;
        // SAFETY: as in `read`.
        let feed = unsafe { &mut *feed.cast::<Self>() };
        feed.answer(|feed| {
            feed.source.seek(match from {
                START => SeekFrom::Start(u64::try_from(by).map_err(io::Error::other)?),
                HERE => SeekFrom::Current(by),
                _ => SeekFrom::End(by),
            })
        })
    }
}

/// Reads the entries one after the other.
pub struct Reader {
    handle: Handle,
    /// The library holds its address.
    feed: Box<Feed>,
    has_password: bool,
    is_open: bool,
    is_locked: bool,
}

impl Reader {
    /// A packed file that is no archive counts as one with a single entry when `may_be_one_file`. The password is for ZIP
    /// archives; the library opens no others.
    pub fn open(source: impl Source + 'static, may_be_one_file: bool, password: Option<&Password>) -> Result<Self> {
        let calls = calls().ok_or(Fault::Missing)?;
        let feed = Feed { source: Box::new(source), block: vec![0; Feed::BLOCK], fault: None };
        // SAFETY: the library makes an archive that belongs to `reader` alone from here on. The texts end with a zero and
        // are only read during the calls. The feed stays where it is until the archive is freed.
        unsafe {
            let archive = (calls.read_new)();
            if archive.is_null() {
                return Err(no_memory());
            }
            let mut reader = Self {
                handle: Handle { calls, archive },
                feed: Box::new(feed),
                has_password: password.is_some(),
                is_open: false,
                is_locked: false,
            };
            (calls.read_support_filter_all)(archive);
            (calls.read_support_format_all)(archive);
            if may_be_one_file {
                (calls.read_support_format_raw)(archive);
            }
            // Older programs wrote names in the letters of the computer's own language and did not say so.
            let letters = CString::new(format!("zip:hdrcharset=CP{}", GetOEMCP())).unwrap_or_default();
            (calls.read_set_options)(archive, letters.as_ptr());
            for mut spelled in password.map(spellings).unwrap_or_default() {
                spelled.0.push(0);
                if let Ok(spelled) = CStr::from_bytes_with_nul(&spelled.0) {
                    (calls.read_add_passphrase)(archive, spelled.as_ptr());
                }
            }
            (calls.read_set_read_callback)(archive, Feed::read);
            (calls.read_set_seek_callback)(archive, Feed::seek);
            (calls.read_set_callback_data)(archive, (&raw mut *reader.feed).cast());
            let answer = (calls.read_open1)(archive);
            reader.is_open = answer == OK || answer == WARNED;
            reader.done_reading(answer)?;
            Ok(reader)
        }
    }

    fn done_reading(&mut self, answer: c_int) -> Result<()> {
        self.handle.done(answer).map_err(|fault| self.why(fault))
    }

    /// The next entry, or none at the end.
    pub fn turn(&mut self) -> Result<Option<Entry>> {
        let Handle { calls, archive } = self.handle;
        let mut entry = null_mut();
        // SAFETY: `entry` belongs to the archive and is only used until the next call of this function.
        unsafe {
            match (calls.read_next_header)(archive, &raw mut entry) {
                END => return Ok(None),
                answer => self.done_reading(answer)?,
            }
            self.is_locked = (calls.entry_is_encrypted)(entry) != 0;
            let name = (calls.entry_pathname_w)(entry);
            let name = if name.is_null() {
                // Its letters are not what the archive says they are.
                let name = (calls.entry_pathname)(entry);
                if name.is_null() { String::new() } else { from_old_letters(CStr::from_ptr(name).to_bytes()) }
            } else {
                let length = (0..).take_while(|&at| *name.add(at) != 0).count();
                OsString::from_wide(std::slice::from_raw_parts(name, length)).to_string_lossy().into_owned()
            };
            let what = match (calls.entry_filetype)(entry) {
                _ if !(calls.entry_hardlink_w)(entry).is_null() => What::Link,
                FILE | 0 => What::File,
                FOLDER => What::Folder,
                _ => What::Link,
            };
            let size = ((calls.entry_size_is_set)(entry) != 0).then(|| (calls.entry_size)(entry).max(0) as u64);
            let changed = ((calls.entry_mtime_is_set)(entry) != 0).then(|| (calls.entry_mtime)(entry));
            Ok(Some(Entry { name, what, size, changed }))
        }
    }

    /// Known once an entry was read.
    pub fn is_one_file(&self) -> bool {
        const RAW: c_int = 0x9_0000;
        self.family() == RAW
    }

    fn family(&self) -> c_int {
        const FAMILY: c_int = 0xFF_0000;
        // SAFETY: only asks a number of a living archive.
        unsafe { (self.handle.calls.format)(self.handle.archive) & FAMILY }
    }

    /// Bytes of the entry; none at its end.
    pub fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        let Handle { calls, archive } = self.handle;
        // SAFETY: the library writes at most as many bytes as `into` has.
        let length = unsafe { (calls.read_data)(archive, into.as_mut_ptr().cast(), into.len()) };
        usize::try_from(length).map_err(|_| self.why(self.handle.fault()))
    }

    /// How many bytes of the file were read so far.
    pub fn done(&self) -> u64 {
        // SAFETY: only asks a number of a living archive; the last filter is the file itself.
        unsafe { (self.handle.calls.filter_bytes)(self.handle.archive, -1) }.max(0) as u64
    }

    /// Whether the entry was read last opens only with a password.
    pub fn is_locked(&self) -> bool {
        self.is_locked
    }

    fn why(&mut self, fault: Fault) -> Fault {
        if let Some(error) = self.feed.fault.take() {
            return Fault::Unread(error);
        }
        if !self.is_open {
            // Asked about its format now, the library would follow a pointer to nowhere.
            return fault;
        }
        // SAFETY: only asks a number of a living archive. Below zero it does not know.
        let has_locked = unsafe { (self.handle.calls.read_has_encrypted_entries)(self.handle.archive) } > 0;
        const RAR: c_int = 0xD_0000;
        const RAR_5: c_int = 0x10_0000;
        match fault {
            Fault::Damaged(why) if why.contains("ncorrect passphrase") => Fault::WrongPassword,
            _ if !self.has_password && (self.is_locked || has_locked) => Fault::Locked,
            Fault::Damaged(why) if matches!(self.family(), RAR | RAR_5) => Fault::Unsure(why),
            other => other,
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: nobody else has this archive.
        unsafe { (self.handle.calls.read_free)(self.handle.archive) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Zip,
    SevenZip,
}

pub struct Writer {
    handle: Handle,
}

impl Writer {
    /// Replaces the file at `path`.
    pub fn create(path: &Path, format: Format) -> Result<Self> {
        let calls = calls().ok_or(Fault::Missing)?;
        // SAFETY: as in `Reader::open`.
        unsafe {
            let archive = (calls.write_new)();
            if archive.is_null() {
                return Err(no_memory());
            }
            let writer = Self { handle: Handle { calls, archive } };
            let done = |answer| writer.handle.done(answer);
            match format {
                Format::Zip => {
                    done((calls.write_set_format_zip)(archive))?;
                    done((calls.write_set_options)(archive, c"zip:hdrcharset=UTF-8".as_ptr()))?;
                }
                Format::SevenZip => done((calls.write_set_format_7zip)(archive))?,
            }
            done((calls.write_open_filename_w)(archive, wide(path.as_os_str()).as_ptr()))?;
            Ok(writer)
        }
    }

    /// What is written from here on belongs to this file or folder.
    pub fn begin(&mut self, entry: &Entry) -> Result<()> {
        let Handle { calls, archive } = self.handle;
        // SAFETY: the entry is made and freed here, and the archive copies what it needs of it.
        unsafe {
            let made = (calls.entry_new)();
            if made.is_null() {
                return Err(no_memory());
            }
            let (kind, rights) = if entry.what == What::Folder { (FOLDER, 0o755) } else { (FILE, 0o644) };
            (calls.entry_copy_pathname_w)(made, wide(OsStr::new(&entry.name)).as_ptr());
            (calls.entry_set_filetype)(made, kind);
            (calls.entry_set_perm)(made, rights);
            if let Some(size) = entry.size {
                (calls.entry_set_size)(made, size as i64);
            }
            if let Some(changed) = entry.changed {
                (calls.entry_set_mtime)(made, changed, 0);
            }
            let answer = (calls.write_header)(archive, made);
            (calls.entry_free)(made);
            self.handle.done(answer)
        }
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        // SAFETY: the library only reads as many bytes as there are.
        let length = unsafe { (self.handle.calls.write_data)(self.handle.archive, bytes.as_ptr().cast(), bytes.len()) };
        if usize::try_from(length) == Ok(bytes.len()) { Ok(()) } else { Err(self.handle.fault()) }
    }

    /// Without this the file is not whole.
    pub fn finish(self) -> Result<()> {
        // SAFETY: closing writes the end; the archive itself is freed when `self` goes.
        self.handle.done(unsafe { (self.handle.calls.write_close)(self.handle.archive) })
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // SAFETY: nobody else has this archive.
        unsafe { (self.handle.calls.write_free)(self.handle.archive) };
    }
}

/// How many bytes still fit on the disk of this folder.
pub fn room(folder: &Path) -> io::Result<u64> {
    let mut free = 0;
    // SAFETY: the path ends with a zero, and the two numbers nobody wants may be left out.
    let answer = unsafe { GetDiskFreeSpaceExW(wide(folder.as_os_str()).as_ptr(), &raw mut free, null_mut(), null_mut()) };
    if answer == 0 { Err(io::Error::last_os_error()) } else { Ok(free) }
}
