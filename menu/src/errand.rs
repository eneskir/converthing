//! Starts the program with what was chosen.

use std::ffi::OsString;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, io, process};

use windows::Win32::Foundation::{HMODULE, MAX_PATH};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
};
use windows_core::{PCWSTR, Result};

pub enum Errand {
    To(&'static str),
    Smaller,
    /// In the window, with what they tell beside what they show.
    Traces,
    Open,
    /// Files of what was copied, in this folder. The name is for what has none.
    Paste {
        to: &'static str,
        named: &'static str,
        folder: String,
    },
}

impl Errand {
    /// The files stand in a list, because the words a program is started with have an end.
    pub fn start(&self, files: &[String]) -> Result<()> {
        let program = program()?;
        let folder = program.parent().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let mut command = Command::new(&program);
        command.args(self.words()).current_dir(folder);
        if matches!(self, Self::Paste { .. }) {
            command.spawn()?;
            return Ok(());
        }
        let list = list(files)?;
        let started = command.arg("--list").arg(&list).spawn();
        if started.is_err() {
            let _ = std::fs::remove_file(list);
        }
        started?;
        Ok(())
    }

    pub fn words(&self) -> Vec<&str> {
        match self {
            Self::To(ending) => vec!["--to", ending],
            Self::Smaller => vec!["--under", "25MB"],
            Self::Traces => vec!["--traces"],
            Self::Open => Vec::new(),
            Self::Paste { to, named, folder } => vec!["--paste", to, "--named", named, folder],
        }
    }
}

fn list(files: &[String]) -> io::Result<PathBuf> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let path = env::temp_dir().join(format!("converthing-{}-{now}.list", process::id()));
    let mut list = BufWriter::new(File::create_new(&path)?);
    for file in files {
        writeln!(list, "{file}")?;
    }
    list.flush()?;
    Ok(path)
}

/// The program stands in the folder of this menu.
pub fn program() -> Result<PathBuf> {
    let mut module = HMODULE::default();
    let mut name = [0; MAX_PATH as usize * 4];
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    // SAFETY: the address is of a function of this very module, which stays loaded while its code runs; the name is
    // written within its place.
    let length = unsafe {
        GetModuleHandleExW(flags, PCWSTR(program as *const () as *const u16), &mut module)?;
        GetModuleFileNameW(Some(module), &mut name)
    };
    let name = name.get(..length as usize).unwrap_or_default();
    Ok(PathBuf::from(OsString::from_wide(name)).with_file_name("converthing.exe"))
}
