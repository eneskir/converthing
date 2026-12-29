//! Has the parts of Windows that draw pages, read text and read out work in a process of their own.
//!
//! Once used, they keep more than a hundred megabytes for as long as the process lives. A program that goes on for days
//! starts itself a second time for them, and ends that when nothing was asked of it for a while.
//!
//! Those that read out do so in any program: a voice of Windows that has only begun ends its whole process now and then
//! (measured: 2 of 320).

use std::env;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use windows::core::{Error, HRESULT, Result};

use crate::error;
use crate::page::{Drawing, Sheets};
use crate::reader::{Engines, Found};
use crate::speech::Reader;

const WORD: &str = "--aside";
/// So long an idle helper waits for more.
const PATIENCE: Duration = Duration::from_secs(10);
/// Longer than anything that is sent, so that nonsense does not ask for all memory.
const MOST: u64 = 1 << 32;

#[derive(Serialize, Deserialize)]
enum Asked {
    /// The path as Windows writes it.
    Open(Vec<u16>),
    Draw(Drawing),
    Languages,
    /// With the dots of the picture.
    Read {
        place: usize,
        width: usize,
        height: usize,
    },
    /// With the text.
    Say {
        voice: String,
    },
}

#[derive(Serialize, Deserialize)]
enum Told {
    Pages(u32),
    /// With the picture.
    Drawn(f64),
    Languages(Vec<String>),
    Found(Found),
    /// With the sound as a WAV file.
    Said,
    Fault(i32),
}

static IS_WANTED: AtomicBool = AtomicBool::new(false);
static IDLE: Mutex<Vec<(Helper, Instant)>> = Mutex::new(Vec::new());

/// To be called first of all by a program that lives long. True when it was started to help another one, and that is over.
pub fn begin() -> bool {
    let has_helped = has_helped();
    IS_WANTED.store(!has_helped, Ordering::Relaxed);
    has_helped
}

/// The same for a program that ends soon. It draws and reads by itself.
pub fn has_helped() -> bool {
    let is_helper = env::args_os().nth(1).is_some_and(|word| word == WORD);
    if is_helper {
        // The other side is gone: so is the work.
        let _ = serve(&mut BufReader::new(io::stdin().lock()), &mut BufWriter::new(io::stdout().lock()));
    }
    is_helper
}

pub fn is_wanted() -> bool {
    IS_WANTED.load(Ordering::Relaxed)
}

/// Ends the helpers that have nothing to do.
pub fn rest() {
    idle().clear();
}

fn idle() -> MutexGuard<'static, Vec<(Helper, Instant)>> {
    IDLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One that has nothing to do and still lives.
fn waiting() -> Option<Helper> {
    let mut idle = idle();
    while let Some((mut helper, _)) = idle.pop() {
        if matches!(helper.child.try_wait(), Ok(None)) {
            return Some(helper);
        }
    }
    None
}

fn serve(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let (mut sheets, mut engines) = (None, None);
    let mut reader: Option<(String, Reader)> = None;
    loop {
        let (asked, data) = receive(from)?;
        let answer = || -> Result<(Told, Vec<u8>)> {
            Ok(match asked {
                Asked::Open(path) => {
                    let opened = Sheets::open(&path)?;
                    let count = opened.count()?;
                    sheets = Some(opened);
                    (Told::Pages(count), Vec::new())
                }
                Asked::Draw(drawing) => {
                    let (data, dots_an_inch) = sheets.as_ref().ok_or_else(broken)?.draw(drawing)?;
                    (Told::Drawn(dots_an_inch), data)
                }
                Asked::Languages => {
                    let engines = engines.insert(Engines::new()?);
                    (Told::Languages(engines.languages()), Vec::new())
                }
                Asked::Read { place, width, height } => {
                    (Told::Found(engines.as_ref().ok_or_else(broken)?.read(place, width, height, &data)?), Vec::new())
                }
                Asked::Say { voice } => {
                    let (_, reader) = match reader.take().filter(|(own, _)| *own == voice) {
                        Some(known) => reader.insert(known),
                        None => reader.insert((voice.clone(), Reader::new(&voice)?)),
                    };
                    (Told::Said, reader.read(&String::from_utf8_lossy(&data))?)
                }
            })
        };
        let (told, data) = answer().unwrap_or_else(|error| (Told::Fault(error.code().0), Vec::new()));
        send(to, &told, &data)?;
    }
}

fn send(to: &mut impl Write, words: &impl Serialize, data: &[u8]) -> io::Result<()> {
    let words = serde_json::to_vec(words)?;
    for part in [&words, data] {
        to.write_all(&(part.len() as u64).to_le_bytes())?;
        to.write_all(part)?;
    }
    to.flush()
}

fn receive<T: DeserializeOwned>(from: &mut impl Read) -> io::Result<(T, Vec<u8>)> {
    let mut part = || {
        let mut length = [0; 8];
        from.read_exact(&mut length)?;
        let length = u64::from_le_bytes(length);
        let mut data = Vec::new();
        if length > MOST || from.by_ref().take(length).read_to_end(&mut data)? as u64 != length {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        Ok(data)
    };
    let (words, data) = (part()?, part()?);
    Ok((serde_json::from_slice(&words)?, data))
}

/// These two are never said by Windows itself: the bit for that is set.
const BROKEN_OFF: HRESULT = HRESULT(0xa000_0001_u32.cast_signed());
const NOT_STARTED: HRESULT = HRESULT(0xa000_0002_u32.cast_signed());

/// The helper ended in the middle, or something was asked that cannot be asked now.
pub fn broken() -> Error {
    BROKEN_OFF.into()
}

/// What went wrong with the helper and not with the file.
pub fn fault(error: &Error) -> Option<error::Error> {
    match error.code() {
        BROKEN_OFF => Some(error::Error::Broken),
        NOT_STARTED => Some(error::Error::MissingPart("the converter itself")),
        _ => None,
    }
}

struct Helper {
    child: Child,
    mouth: BufWriter<ChildStdin>,
    ear: BufReader<ChildStdout>,
}

impl Helper {
    fn start() -> io::Result<Self> {
        Self::run(Command::new(env::current_exe()?).arg(WORD))
    }

    fn run(command: &mut Command) -> io::Result<Self> {
        const NO_WINDOW: u32 = 0x0800_0000;
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(NO_WINDOW);
        let mut child = command.spawn()?;
        tether::tie(&child)?;
        let pipes = child.stdin.take().zip(child.stdout.take());
        let (mouth, ear) = pipes.ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(Self { child, mouth: BufWriter::new(mouth), ear: BufReader::new(ear) })
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A helper for one document or one reader. Afterwards it is there for the next.
pub struct Aside(Mutex<Option<Helper>>);

impl Aside {
    pub fn new() -> Result<Self> {
        let helper = waiting().map_or_else(Helper::start, Ok).map_err(|_| Error::from(NOT_STARTED))?;
        Ok(Self(Mutex::new(Some(helper))))
    }

    fn ask(&self, asked: &Asked, data: &[u8]) -> Result<(Told, Vec<u8>)> {
        let mut place = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // One that broke off in the middle is of no more use.
        let mut helper = place.take().ok_or_else(broken)?;
        send(&mut helper.mouth, asked, data).map_err(|_| broken())?;
        let answer = receive(&mut helper.ear).map_err(|_| broken())?;
        *place = Some(helper);
        match answer {
            (Told::Fault(code), _) => Err(HRESULT(code).into()),
            answer => Ok(answer),
        }
    }

    /// Opens a document and tells how many pages it has.
    pub fn open(&self, path: Vec<u16>) -> Result<u32> {
        if let (Told::Pages(count), _) = self.ask(&Asked::Open(path), &[])? { Ok(count) } else { Err(broken()) }
    }

    pub fn draw(&self, drawing: Drawing) -> Result<(Vec<u8>, f64)> {
        if let (Told::Drawn(dots), data) = self.ask(&Asked::Draw(drawing), &[])? { Ok((data, dots)) } else { Err(broken()) }
    }

    pub fn languages(&self) -> Result<Vec<String>> {
        if let (Told::Languages(names), _) = self.ask(&Asked::Languages, &[])? { Ok(names) } else { Err(broken()) }
    }

    pub fn read(&self, place: usize, width: usize, height: usize, dots: &[u8]) -> Result<Found> {
        if let (Told::Found(found), _) = self.ask(&Asked::Read { place, width, height }, dots)? {
            Ok(found)
        } else {
            Err(broken())
        }
    }

    /// The sound of a text as a WAV file.
    pub fn say(&self, voice: &str, text: &str) -> Result<Vec<u8>> {
        let asked = Asked::Say { voice: voice.to_owned() };
        if let (Told::Said, wave) = self.ask(&asked, text.as_bytes())? { Ok(wave) } else { Err(broken()) }
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        let helper = self.0.get_mut().unwrap_or_else(PoisonError::into_inner).take();
        let Some(helper) = helper else { return };
        idle().push((helper, Instant::now()));
        thread::spawn(|| {
            thread::sleep(PATIENCE);
            idle().retain(|(_, since)| since.elapsed() < PATIENCE);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_sent_arrives_and_nonsense_does_not() {
        let mut pipe = Vec::new();
        send(&mut pipe, &Asked::Read { place: 1, width: 2, height: 3 }, &[1, 2, 3]).unwrap();
        let (asked, data) = receive::<Asked>(&mut pipe.as_slice()).unwrap();
        assert!(matches!(asked, Asked::Read { place: 1, width: 2, height: 3 }) && data == [1, 2, 3]);
        for length in 0..pipe.len() {
            assert!(receive::<Asked>(&mut &pipe[..length]).is_err());
        }
        assert!(receive::<Asked>(&mut [0xff; 40].as_slice()).is_err());
    }

    #[test]
    fn a_helper_that_ended_while_it_waited_is_not_asked() {
        let mut dead = Helper::run(Command::new("cmd").args(["/c", "exit"])).unwrap();
        dead.child.wait().unwrap();
        let alive = Helper::run(&mut Command::new("cmd")).unwrap();
        let number = alive.child.id();
        idle().extend([(alive, Instant::now()), (dead, Instant::now())]);
        assert_eq!(waiting().map(|helper| helper.child.id()), Some(number));
        assert!(waiting().is_none());
    }

    #[test]
    fn a_helper_that_breaks_off_is_no_damaged_file() {
        let mute = Aside(Mutex::new(Some(Helper::run(Command::new("cmd").args(["/c", "exit"])).unwrap())));
        let error = mute.languages().unwrap_err();
        assert!(matches!(fault(&error), Some(error::Error::Broken)));
        assert!(fault(&HRESULT(0x8000_4005_u32.cast_signed()).into()).is_none());
    }

    #[test]
    fn a_question_out_of_turn_is_answered_with_a_fault() {
        let mut pipe = Vec::new();
        send(&mut pipe, &Asked::Read { place: 0, width: 1, height: 1 }, &[0]).unwrap();
        let mut answer = Vec::new();
        assert!(serve(&mut pipe.as_slice(), &mut answer).is_err());
        assert!(matches!(receive(&mut answer.as_slice()), Ok((Told::Fault(_), _))));
    }
}
