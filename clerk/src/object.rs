//! Talks to an object of another program by the names of what it can do, as scripts do.

use std::mem::ManuallyDrop;
use std::ptr::null;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{DISP_E_EXCEPTION, DISP_E_PARAMNOTFOUND, RPC_E_CALL_REJECTED, RPC_E_SERVERCALL_RETRYLATER};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CLSIDFromProgID, CoCreateInstance, DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET,
    DISPATCH_PROPERTYPUT, DISPPARAMS, EXCEPINFO, IDispatch,
};
use windows::Win32::System::Ole::DISPID_PROPERTYPUT;
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_ERROR};
use windows::core::{BSTR, GUID, HRESULT, PCWSTR};

/// What went wrong, in the number and the words of the other program.
#[derive(Debug)]
pub struct Trouble {
    pub number: i32,
    pub words: String,
}

impl From<windows::core::Error> for Trouble {
    fn from(error: windows::core::Error) -> Self {
        Self { number: error.code().0, words: error.message() }
    }
}

pub type Result<T> = std::result::Result<T, Trouble>;

/// Stands for a value that is not given.
pub fn none() -> VARIANT {
    let error = VARIANT_0_0_0 { scode: DISP_E_PARAMNOTFOUND.0 };
    let inner = VARIANT_0_0 { vt: VT_ERROR, wReserved1: 0, wReserved2: 0, wReserved3: 0, Anonymous: error };
    VARIANT { Anonymous: VARIANT_0 { Anonymous: ManuallyDrop::new(inner) } }
}

/// Whether this Windows knows a program by this name.
pub fn is_known(program: &str) -> bool {
    class(program).is_ok()
}

fn class(program: &str) -> windows::core::Result<GUID> {
    // SAFETY: the name ends with a zero and lives as long as the call.
    unsafe { CLSIDFromProgID(PCWSTR(wide(program).as_ptr())) }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub struct Object(IDispatch);

impl Object {
    /// Starts the program, or joins the one that runs when it lets itself be shared.
    pub fn start(program: &str) -> Result<Self> {
        let class = class(program)?;
        // SAFETY: the thread that calls has begun with COM.
        Ok(Self(patiently(|| Ok(unsafe { CoCreateInstance(&class, None, CLSCTX_LOCAL_SERVER) }?))?))
    }

    pub fn set(&self, name: &str, value: impl Into<VARIANT>) -> Result<()> {
        self.ask(name, DISPATCH_PROPERTYPUT, vec![value.into()]).map(drop)
    }

    pub fn number(&self, name: &str) -> Result<i32> {
        Ok(i32::try_from(&self.ask(name, DISPATCH_PROPERTYGET, Vec::new())?)?)
    }

    pub fn truth(&self, name: &str) -> Result<bool> {
        Ok(bool::try_from(&self.ask(name, DISPATCH_PROPERTYGET, Vec::new())?)?)
    }

    pub fn text(&self, name: &str) -> Result<String> {
        Ok(BSTR::try_from(&self.ask(name, DISPATCH_PROPERTYGET, Vec::new())?)?.to_string())
    }

    pub fn object(&self, name: &str) -> Result<Self> {
        self.make(name, Vec::new())
    }

    /// An object that comes of it, such as a document that was opened.
    pub fn make(&self, name: &str, given: Vec<VARIANT>) -> Result<Self> {
        let answer = self.ask(name, DISPATCH_METHOD | DISPATCH_PROPERTYGET, given)?;
        Ok(Self(IDispatch::try_from(&answer)?))
    }

    pub fn call(&self, name: &str, given: Vec<VARIANT>) -> Result<()> {
        self.ask(name, DISPATCH_METHOD, given).map(drop)
    }

    fn ask(&self, name: &str, how: DISPATCH_FLAGS, mut given: Vec<VARIANT>) -> Result<VARIANT> {
        // The last one comes first.
        given.reverse();
        let mut number = 0;
        // SAFETY: the name ends with a zero, and one number is written for one name.
        patiently(|| Ok(unsafe { self.0.GetIDsOfNames(&GUID::zeroed(), &PCWSTR(wide(name).as_ptr()), 1, 0, &raw mut number) }?))?;
        let mut put = DISPID_PROPERTYPUT;
        let is_put = how == DISPATCH_PROPERTYPUT;
        let all = DISPPARAMS {
            rgvarg: given.as_mut_ptr(),
            rgdispidNamedArgs: if is_put { &raw mut put } else { null::<i32>().cast_mut() },
            cArgs: given.len() as u32,
            cNamedArgs: is_put.into(),
        };
        patiently(|| {
            let mut answer = VARIANT::default();
            let mut more = EXCEPINFO::default();
            // SAFETY: `all` points to `given` and `put`, which outlive the call; the other program only fills the two others.
            let done =
                unsafe { self.0.Invoke(number, &GUID::zeroed(), 0, how, &all, Some(&raw mut answer), Some(&raw mut more), None) };
            // SAFETY: its texts belong to the one who asked, and each is taken once.
            let [_source, words, _help] = unsafe {
                [&mut more.bstrSource, &mut more.bstrDescription, &mut more.bstrHelpFile].map(|text| ManuallyDrop::take(text))
            };
            match done {
                Ok(()) => Ok(answer),
                Err(error) if error.code() == DISP_E_EXCEPTION => Err(told(&more, &words)),
                Err(error) => Err(error.into()),
            }
        })
    }
}

fn told(more: &EXCEPINFO, words: &BSTR) -> Trouble {
    let number = if more.scode != 0 { more.scode } else { more.wCode.into() };
    let words = if words.is_empty() { HRESULT(number).message() } else { words.to_string() };
    Trouble { number, words }
}

/// A program that is busy asks to be called again.
fn patiently<T>(mut call: impl FnMut() -> Result<T>) -> Result<T> {
    const TRIES: u32 = 100;
    for _ in 1..TRIES {
        match call() {
            Err(Trouble { number, .. }) if [RPC_E_CALL_REJECTED.0, RPC_E_SERVERCALL_RETRYLATER.0].contains(&number) => {
                sleep(Duration::from_millis(100));
            }
            other => return other,
        }
    }
    call()
}
