//! What the converter needs of Windows and cannot ask for itself, because it allows no unsafe code: helper programs that end
//! when this one does, however it ends, and what somebody copied.

pub mod clipboard;

use std::ffi::c_void;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::ptr::null;
use std::sync::OnceLock;

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};

/// Windows closes the job with the last program that holds it, and the job takes its programs along.
pub fn tie(child: &Child) -> io::Result<()> {
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = match JOB.get() {
        Some(job) => *job,
        None => {
            let made = job()?;
            *JOB.get_or_init(|| made)
        }
    };
    put(child.as_raw_handle(), job)
}

/// The same for a program that another one started. It gets a job of its own: Windows lets nothing more into a job once
/// programs of different origin are in it. The handle needs the rights to end the program and to set its limits.
pub fn tie_foreign(program: *mut c_void) -> io::Result<Tie> {
    let job = job()?;
    put(program, job)?;
    Ok(Tie(job))
}

/// What holds a foreign program to this one.
pub struct Tie(usize);

impl Tie {
    /// From here on the program stays when this one ends.
    pub fn loosen(&self) -> io::Result<()> {
        limit(self.0, 0)
    }
}

fn put(program: *mut c_void, job: usize) -> io::Result<()> {
    // SAFETY: a job is never closed while this program runs, and Windows refuses a handle that is none.
    done(unsafe { AssignProcessToJobObject(job as _, program) })
}

fn job() -> io::Result<usize> {
    // SAFETY: a job without a name or special rights needs no pointers.
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    limit(job as usize, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
    Ok(job as usize)
}

fn limit(job: usize, flags: u32) -> io::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = flags;
    // SAFETY: `limits` is the structure this information class asks for, passed with its own size.
    done(unsafe {
        SetInformationJobObject(
            job as _,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })
}

fn done(answer: i32) -> io::Result<()> {
    if answer == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}
