//! ONNX Runtime, through the few entries of its table that are needed. They keep their places in all later versions.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::{ptr, slice, thread};

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};

/// The first version that can do all that the networks ask for.
const VERSION: u32 = 32;

type Status = *mut c_void;
type Thing = *mut c_void;

#[repr(C)]
struct Base {
    table: unsafe extern "system" fn(u32) -> *const Entry,
    version: unsafe extern "system" fn() -> *const c_char,
}

type Entry = *const c_void;

/// Where an entry stands in the table, and how it is called.
macro_rules! entries {
    ($($name:ident = $at:literal: fn($($kind:ty),*) $(-> $back:ty)?;)*) => {
        struct Table { $($name: unsafe extern "system" fn($($kind),*) $(-> $back)?),* }

        impl Table {
            /// # Safety
            /// `table` is the one of the runtime, for [`VERSION`].
            unsafe fn read(table: *const Entry) -> Self {
                // SAFETY: the table is longer than these places, and each holds a function of this form.
                unsafe { Self { $($name: std::mem::transmute::<Entry, unsafe extern "system" fn($($kind),*) $(-> $back)?>(*table.add($at))),* } }
            }
        }
    };
}

entries! {
    message = 2: fn(Status) -> *const c_char;
    create_room = 3: fn(c_int, *const c_char, *mut Thing) -> Status;
    tell_nobody = 6: fn(Thing) -> Status;
    open = 7: fn(Thing, *const u16, Thing, *mut Thing) -> Status;
    run = 9: fn(Thing, Thing, *const *const c_char, *const Thing, usize, *const *const c_char, usize, *mut Thing) -> Status;
    create_wishes = 10: fn(*mut Thing) -> Status;
    plan_no_memory = 17: fn(Thing) -> Status;
    keep_no_memory = 19: fn(Thing) -> Status;
    use_hands = 24: fn(Thing, c_int) -> Status;
    lend = 49: fn(Thing, *mut c_void, usize, *const i64, usize, c_int, *mut Thing) -> Status;
    values = 51: fn(Thing, *mut *mut c_void) -> Status;
    count = 64: fn(Thing, *mut usize) -> Status;
    shape = 65: fn(Thing, *mut Thing) -> Status;
    create_place = 69: fn(c_int, c_int, *mut Thing) -> Status;
    free_status = 93: fn(Status);
    free_value = 96: fn(Thing);
    free_shape = 99: fn(Thing);
}

/// It lives as long as the program, which does one task and ends.
pub struct Network {
    table: Table,
    session: Thing,
    place: Thing,
}

impl Network {
    pub fn open(model: &Path) -> Result<Self, String> {
        const ONLY_FAULTS: c_int = 3;
        let library = std::env::current_exe().map_err(|error| error.to_string())?.with_file_name("onnxruntime.dll");
        let library = wide(&library);
        // SAFETY: the name ends with a zero. With its whole path no other library of this name is taken, as Windows has one.
        let library = unsafe { LoadLibraryExW(library.as_ptr(), ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if library.is_null() {
            return Err("onnxruntime.dll could not be opened".into());
        }
        // SAFETY: the library stays open, and its only named entry gives the base in every version.
        let table = unsafe {
            let base = GetProcAddress(library, c"OrtGetApiBase".as_ptr().cast()).ok_or("onnxruntime.dll is another library")?;
            let base =
                std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn() -> *const Base>(base);
            let base = &*base();
            let table = (base.table)(VERSION);
            if table.is_null() {
                let version = CStr::from_ptr((base.version)()).to_string_lossy();
                return Err(format!("onnxruntime.dll is too old: {version}"));
            }
            Table::read(table)
        };
        let hands = thread::available_parallelism().map_or(2, |all| all.get() / 2).clamp(1, 8);
        let model = wide(model);
        let (mut room, mut wishes, mut session, mut place) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        // SAFETY: each thing is made before it is used, and all names end with a zero.
        unsafe {
            table.check((table.create_room)(ONLY_FAULTS, c"eye".as_ptr(), &mut room))?;
            table.check((table.tell_nobody)(room))?;
            table.check((table.create_wishes)(&mut wishes))?;
            table.check((table.use_hands)(wishes, hands as c_int))?;
            table.check((table.plan_no_memory)(wishes))?;
            table.check((table.keep_no_memory)(wishes))?;
            table.check((table.open)(room, model.as_ptr(), wishes, &mut session))?;
            table.check((table.create_place)(0, 0, &mut place))?;
        }
        Ok(Self { table, session, place })
    }

    /// Gives this network the three planes of a picture, and takes what it makes of them.
    pub fn run(
        &self,
        (from, to): (&CStr, &CStr),
        planes: &mut [f32],
        (width, height): (usize, usize),
    ) -> Result<Vec<f32>, String> {
        const FLOAT: c_int = 1;
        let shape = [1, crate::COLOURS as i64, height as i64, width as i64];
        if planes.len() != width * height * crate::COLOURS {
            return Err("the picture has another size".into());
        }
        let table = &self.table;
        let (mut given, mut made) = (ptr::null_mut(), ptr::null_mut());
        // SAFETY: the values live until the end of this function, longer than what was lent of them; what is made is copied
        // before it is freed, and its length is the one that the runtime tells.
        unsafe {
            let bytes = size_of_val(planes);
            table.check((table.lend)(
                self.place,
                planes.as_mut_ptr().cast(),
                bytes,
                shape.as_ptr(),
                shape.len(),
                FLOAT,
                &mut given,
            ))?;
            let done =
                table.check((table.run)(self.session, ptr::null_mut(), &from.as_ptr(), &given, 1, &to.as_ptr(), 1, &mut made));
            (table.free_value)(given);
            done?;
            let taken = self.taken(made);
            (table.free_value)(made);
            taken
        }
    }

    /// # Safety
    /// `made` is a value that the runtime made, of floats.
    unsafe fn taken(&self, made: Thing) -> Result<Vec<f32>, String> {
        let table = &self.table;
        let (mut shape, mut count, mut values) = (ptr::null_mut(), 0, ptr::null_mut());
        // SAFETY: as above.
        unsafe {
            table.check((table.shape)(made, &mut shape))?;
            let counted = table.check((table.count)(shape, &mut count));
            (table.free_shape)(shape);
            counted?;
            table.check((table.values)(made, &mut values))?;
            Ok(slice::from_raw_parts(values.cast::<f32>(), count).to_vec())
        }
    }
}

impl Table {
    /// # Safety
    /// `status` was just given by an entry of this table.
    unsafe fn check(&self, status: Status) -> Result<(), String> {
        if status.is_null() {
            return Ok(());
        }
        // SAFETY: the message lives as long as its status.
        unsafe {
            let message = CStr::from_ptr((self.message)(status)).to_string_lossy().into_owned();
            (self.free_status)(status);
            Err(message)
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}
