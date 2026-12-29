//! The entries of Converthing in the menu of the file explorer. They read no file and convert nothing: they look at the
//! names, or at the forms of what was copied, show what the converter offers for them, and start the program that stands
//! beside this.

pub mod choice;
mod command;
mod errand;
mod words;

use std::ffi::c_void;

use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_POINTER, S_FALSE, S_OK};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::UI::Shell::IExplorerCommand;
use windows_core::{BOOL, GUID, HRESULT, IUnknown, Interface, Ref, Result, implement};

use command::{Command, Held};

/// Under which the package tells Windows of the menu for files.
pub const MENU: GUID = GUID::from_u128(0x3641cd7f_e8fc_4eb6_8e7e_ca57f22545bd);

/// The same for the menu of the empty place in a folder.
pub const PASTE_MENU: GUID = GUID::from_u128(0x5d0e6c52_7a1b_4f43_9c0e_1b6a4f0c9d27);

#[implement(IClassFactory)]
struct Maker(fn() -> Command, Held);

impl IClassFactory_Impl for Maker_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, wanted: *const GUID, made: *mut *mut c_void) -> Result<()> {
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let command: IExplorerCommand = (self.0)().into();
        // SAFETY: Windows gives the place for the answer, and `query` writes only there.
        unsafe { command.query(wanted, made).ok() }
    }

    fn LockServer(&self, is_locked: BOOL) -> Result<()> {
        Held::lock(is_locked.as_bool());
        Ok(())
    }
}

/// # Safety
/// Windows calls it, with places that it owns.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(class: *const GUID, wanted: *const GUID, made: *mut *mut c_void) -> HRESULT {
    if class.is_null() || wanted.is_null() || made.is_null() {
        return E_POINTER;
    }
    // SAFETY: none of the places is empty, as was just seen.
    unsafe {
        *made = std::ptr::null_mut();
        let make = match *class {
            MENU => Command::menu,
            PASTE_MENU => Command::paste_menu,
            _ => return CLASS_E_CLASSNOTAVAILABLE,
        };
        let maker: IClassFactory = Maker(make, Held::new()).into();
        maker.query(wanted, made)
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if Held::is_any() { S_FALSE } else { S_OK }
}
