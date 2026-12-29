//! The functions of libarchive that are used, as its headers `archive.h` and `archive_entry.h` declare them.

use std::ffi::{c_char, c_int, c_long, c_void};
use std::mem::transmute;
use std::ptr::null_mut;
use std::sync::OnceLock;

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::core::w;

/// Gives the next bytes of a file: it says where they are and how many. None are its end.
type Read = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *const c_void) -> isize;
/// Goes to another place of a file, told as in C, and says which it is.
type Seek = unsafe extern "C" fn(*mut c_void, *mut c_void, i64, c_int) -> i64;

macro_rules! calls {
    ($($name:ident($($given:ty),*) $(-> $answer:ty)?;)*) => {
        pub struct Calls {
            $(pub $name: unsafe extern "C" fn($($given),*) $(-> $answer)?,)*
        }

        fn load() -> Option<Calls> {
            // SAFETY: only the folder of Windows is searched, and the library is never let go, so its functions stay. Each
            // has the shape that the headers give it.
            unsafe {
                let library = LoadLibraryExW(w!("archiveint.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                if library.is_null() {
                    return None;
                }
                Some(Calls {
                    $($name: transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($given),*) $(-> $answer)?>(
                        GetProcAddress(library, concat!("archive_", stringify!($name), "\0").as_ptr())?,
                    ),)*
                })
            }
        }
    };
}

calls! {
    error_string(*mut c_void) -> *const c_char;
    filter_bytes(*mut c_void, c_int) -> i64;
    format(*mut c_void) -> c_int;
    read_new() -> *mut c_void;
    read_free(*mut c_void) -> c_int;
    read_support_filter_all(*mut c_void) -> c_int;
    read_support_format_all(*mut c_void) -> c_int;
    read_support_format_raw(*mut c_void) -> c_int;
    read_set_options(*mut c_void, *const c_char) -> c_int;
    read_add_passphrase(*mut c_void, *const c_char) -> c_int;
    read_set_read_callback(*mut c_void, Read) -> c_int;
    read_set_seek_callback(*mut c_void, Seek) -> c_int;
    read_set_callback_data(*mut c_void, *mut c_void) -> c_int;
    read_open1(*mut c_void) -> c_int;
    read_next_header(*mut c_void, *mut *mut c_void) -> c_int;
    read_data(*mut c_void, *mut c_void, usize) -> isize;
    read_has_encrypted_entries(*mut c_void) -> c_int;
    entry_new() -> *mut c_void;
    entry_free(*mut c_void);
    entry_pathname_w(*mut c_void) -> *const u16;
    entry_pathname(*mut c_void) -> *const c_char;
    entry_hardlink_w(*mut c_void) -> *const u16;
    entry_filetype(*mut c_void) -> u32;
    entry_size(*mut c_void) -> i64;
    entry_size_is_set(*mut c_void) -> c_int;
    entry_mtime(*mut c_void) -> i64;
    entry_mtime_is_set(*mut c_void) -> c_int;
    entry_is_encrypted(*mut c_void) -> c_int;
    entry_copy_pathname_w(*mut c_void, *const u16);
    entry_set_filetype(*mut c_void, u32);
    entry_set_perm(*mut c_void, u32);
    entry_set_size(*mut c_void, i64);
    entry_set_mtime(*mut c_void, i64, c_long);
    write_new() -> *mut c_void;
    write_free(*mut c_void) -> c_int;
    write_close(*mut c_void) -> c_int;
    write_set_format_zip(*mut c_void) -> c_int;
    write_set_format_7zip(*mut c_void) -> c_int;
    write_set_options(*mut c_void, *const c_char) -> c_int;
    write_open_filename_w(*mut c_void, *const u16) -> c_int;
    write_header(*mut c_void, *mut c_void) -> c_int;
    write_data(*mut c_void, *const c_void, usize) -> isize;
}

/// None when this Windows does not have them all.
pub fn calls() -> Option<&'static Calls> {
    static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
    CALLS.get_or_init(load).as_ref()
}
