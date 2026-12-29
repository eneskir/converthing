//! Takes the background out of a picture, and draws it larger than it is. Trained networks do both, on this computer. They
//! stand in the folder `sight` beside this program.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::ops::ControlFlow;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::convert::offers;
use crate::error::{Error, Result};
use crate::kind::{Family, Kind};
use crate::media::dots::Dots;
use crate::media::{self, Progress};

mod edge;

/// What is done to a picture before it becomes another file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Touch {
    /// Only what the picture shows stays, and around it one sees through.
    pub no_ground: bool,
    /// 2 or 4 times as wide and as high, or 1.
    pub times: usize,
}

impl Default for Touch {
    fn default() -> Self {
        Self { no_ground: false, times: 1 }
    }
}

impl Touch {
    pub fn is_none(self) -> bool {
        self == Self::default()
    }
}

/// How many times as large a picture can become.
pub const TIMES: [usize; 2] = [2, 4];
/// So many dots a picture may have at the most that was made larger.
pub const MOST_DOTS: usize = 200_000_000;
pub(crate) const GUESSED: &str = "its fine detail is guessed, so check small text and faces";

const COLOURS: usize = 3;
const PART: Error = Error::MissingPart("the part that looks at pictures");
/// The network sees a picture this wide and high.
const SEEN: usize = 1024;

pub fn can(from: Kind) -> bool {
    from.family() == Family::Picture && media::is_picture(from)
}

/// Whether the networks are here.
pub fn is_here() -> bool {
    ["eye.exe", "onnxruntime.dll", "subject.onnx", "enlarge.onnx"].iter().all(|name| room().join(name).is_file())
}

/// Whether a file of this kind can become that one with its background gone, or larger.
pub fn reaches(from: Kind, to: Kind) -> bool {
    static IS_HERE: OnceLock<bool> = OnceLock::new();
    // A GIF nearly always moves, and only a still picture can be touched.
    let is_picture = matches!(to.family(), Family::Picture | Family::Design) || matches!(to, Kind::Pdf | Kind::Svg);
    can(from) && from != Kind::Gif && is_picture && (to == Kind::Png || way_from_png(to)) && *IS_HERE.get_or_init(is_here)
}

fn way_from_png(to: Kind) -> bool {
    offers(Kind::Png).any(|kind| kind == to)
}

/// The picture without its background, as a PNG at most this long, to be looked at before anything is written.
pub fn preview(path: &Path, longest: u32) -> Result<Vec<u8>> {
    let from = Kind::of(path)?.filter(|&kind| can(kind)).ok_or(Error::Unknown)?;
    media::cleared(path, from, longest)
}

fn room() -> PathBuf {
    let beside = || Some(std::env::current_exe().ok()?.parent()?.join("sight"));
    std::env::var_os("CONVERTHING_SIGHT").map(PathBuf::from).or_else(beside).unwrap_or_default()
}

/// The picture after that, as a PAM with four parts for each dot. `folder` is empty and only for this.
pub(crate) fn touched(dots: Dots, touch: Touch, folder: &Path, progress: Progress) -> Result<Vec<u8>> {
    if !is_here() {
        return Err(PART);
    }
    let (width, height) = (dots.width, dots.height);
    let (wide, high) = (width * touch.times, height * touch.times);
    if touch.times > 1 && wide.saturating_mul(high) > MOST_DOTS {
        return Err(Error::Unsupported("enlarging a picture to more than 200 million dots".into()));
    }
    let own: Vec<u8> = dots.bytes.iter().skip(3).step_by(4).copied().collect();
    let is_clear = own.iter().any(|&share| share < u8::MAX);
    let colours: Vec<u8> = dots.bytes.as_chunks::<4>().0.iter().flat_map(|dot| [dot[0], dot[1], dot[2]]).collect();
    // Finding what the picture shows takes a few seconds, drawing it larger up to many minutes.
    let first = if touch.times > 1 { 0.1 } else { 1.0 };
    let mask = if touch.no_ground { Some(subject(dots, is_clear, &|done| progress(done * first))?) } else { None };
    let begun = if mask.is_some() { first } else { 0.0 };
    let colours = if touch.times > 1 {
        enlarged(&colours, (width, height), touch.times, folder, &|done| progress(begun + done * (1.0 - begun)))?
    } else {
        colours
    };
    if colours.len() != wide * high * COLOURS {
        return Err(Error::Broken);
    }
    let own =
        is_clear.then(|| edge::Plane { width, height, values: own.iter().map(|&share| f32::from(share) / 255.0).collect() });
    let mut pam = format!("P7\nWIDTH {wide}\nHEIGHT {high}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n").into_bytes();
    pam.try_reserve_exact(wide * high * 4).map_err(|_| Error::NoMemory)?;
    edge::join(&colours, (wide, high), own.as_ref(), mask.as_ref(), &mut pam);
    Ok(pam)
}

/// How much of each dot belongs to what the picture shows.
fn subject(dots: Dots, is_clear: bool, progress: Progress) -> Result<edge::Plane> {
    /// Below this nothing was found.
    const LEAST: f32 = 0.001;
    let small = media::drawn_as(dots, is_clear, (SEEN, SEEN))?;
    let size = SEEN.to_string();
    let mut command = Command::new(room().join("eye.exe"));
    command.arg("subject").arg(room().join("subject.onnx")).args([&size, &size]);
    let seen = ask(command, &small, progress)?;
    let values: Vec<f32> =
        seen.as_chunks::<2>().0.iter().map(|two| edge::sure(f32::from(u16::from_le_bytes(*two)) / 65535.0)).collect();
    if values.len() != SEEN * SEEN {
        return Err(Error::Broken);
    }
    if values.iter().sum::<f32>() < LEAST * values.len() as f32 {
        return Err(Error::Lacks("subject"));
    }
    Ok(edge::Plane { width: SEEN, height: SEEN, values })
}

/// The graphics card draws it in a fraction of the time; without a suitable one the processor does.
fn enlarged(colours: &[u8], size: (usize, usize), times: usize, folder: &Path, progress: Progress) -> Result<Vec<u8>> {
    match by_card(colours, size, times, folder, progress) {
        Ok(Some(drawn)) if is_alike(colours, size, &drawn, times) => return Ok(drawn),
        Err(Error::Stopped) => return Err(Error::Stopped),
        _ => {}
    }
    let mut command = Command::new(room().join("eye.exe"));
    command.arg("enlarge").arg(room().join("enlarge.onnx"));
    command.args([size.0, size.1, times].map(|number| number.to_string()));
    ask(command, colours, progress)
}

fn by_card(
    colours: &[u8],
    (width, height): (usize, usize),
    times: usize,
    folder: &Path,
    progress: Progress,
) -> Result<Option<Vec<u8>>> {
    const PROGRAM: &str = "realesrgan-ncnn-vulkan.exe";
    let program = room().join(PROGRAM);
    if !program.is_file() {
        return Ok(None);
    }
    fs::write(folder.join("small.png"), media::quick_png(colours, (width, height))?)?;
    let mut command = Command::new(program);
    command.args(["-i", "small.png", "-o", "large.png", "-f", "png", "-n", "realesrgan-x4plus", "-m"]).arg(room().join("models"));
    command.current_dir(folder);
    ask(command, &[], progress)?;
    let large = folder.join("large.png");
    if !large.is_file() {
        return Ok(None);
    }
    Ok(Some(media::colours_in(&large, (width * times, height * times))?))
}

/// Some graphics cards draw black, or noise. A larger picture is the same one seen from far.
fn is_alike(before: &[u8], (width, height): (usize, usize), after: &[u8], times: usize) -> bool {
    const MOST: u64 = 16;
    const PLACES: usize = 40_000;
    if after.len() != before.len() * times * times {
        return false;
    }
    let step = (width * height / PLACES).max(1);
    let (mut apart, mut count) = (0, 0);
    for at in (0..width * height).step_by(step) {
        let (x, y) = (at % width, at / width);
        for plane in 0..COLOURS {
            let parts = (0..times * times).map(|part| {
                let (x, y) = (x * times + part % times, y * times + part / times);
                u64::from(after[(y * width * times + x) * COLOURS + plane])
            });
            apart += (parts.sum::<u64>() / (times * times) as u64).abs_diff(u64::from(before[at * COLOURS + plane]));
            count += 1;
        }
    }
    apart <= MOST * count
}

/// Runs the program out of sight, gives it these bytes and takes what it writes. It tells in hundredths how far it is.
fn ask(mut command: Command, given: &[u8], progress: Progress) -> Result<Vec<u8>> {
    const HIDDEN_AND_BEHIND: u32 = 0x0800_0000 | 0x0000_4000;
    command.creation_flags(HIDDEN_AND_BEHIND).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| if error.kind() == io::ErrorKind::NotFound { PART } else { error.into() })?;
    tether::tie(&child)?;
    let (inlet, outlet, complaints) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let hundredths = AtomicU32::new(0);
    thread::scope(|scope| {
        // A program that ends early is told by its status.
        scope.spawn(|| inlet.map(|mut inlet| inlet.write_all(given)));
        let taken = scope.spawn(|| {
            let mut taken = Vec::new();
            outlet.map_or(Ok(0), |mut outlet| outlet.read_to_end(&mut taken)).map(|_| taken)
        });
        scope.spawn(|| {
            for line in complaints.into_iter().flat_map(|pipe| BufReader::new(pipe).split(b'\n')).map_while(io::Result::ok) {
                if let Some(done) = share(&String::from_utf8_lossy(&line)) {
                    hundredths.store(done, Ordering::Relaxed);
                }
            }
        });
        let is_done = wait(&mut child, &hundredths, progress)?;
        let taken = taken.join().map_err(|_| Error::Broken)??;
        if is_done { Ok(taken) } else { Err(Error::Broken) }
    })
}

fn wait(child: &mut Child, hundredths: &AtomicU32, progress: Progress) -> Result<bool> {
    const PAUSE: Duration = Duration::from_millis(50);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if progress(hundredths.load(Ordering::Relaxed) as f32 / 100.0) == ControlFlow::Break(()) {
            child.kill()?;
            child.wait()?;
            return Err(Error::Stopped);
        }
        thread::sleep(PAUSE);
    }
}

fn share(line: &str) -> Option<u32> {
    let told = line.trim().strip_prefix("progress = ").unwrap_or(line.trim()).strip_suffix('%')?;
    told.replace(',', ".").parse::<f32>().ok().map(|done| done.clamp(0.0, 100.0) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_programs_tell_how_far_they_are() {
        assert_eq!(share("progress = 25%"), Some(25));
        assert_eq!(share("66.67%\r"), Some(66));
        assert_eq!(share("66,67%"), Some(66));
        assert_eq!(share("[0 Some card]  fp16-p/s/a=1/1/1"), None);
    }

    #[test]
    fn a_black_picture_is_not_the_same_one() {
        let before: Vec<u8> = (0..8 * 6 * 3).map(|at| (at * 7 % 200 + 40) as u8).collect();
        let row = |y: usize| (0..16).flat_map(move |x| (0..3).map(move |plane| (y / 2 * 8 + x / 2) * 3 + plane));
        let after: Vec<u8> = (0..12).flat_map(row).map(|at| before[at]).collect();
        assert!(is_alike(&before, (8, 6), &after, 2));
        assert!(!is_alike(&before, (8, 6), &vec![0; after.len()], 2));
        assert!(!is_alike(&before, (8, 6), &before, 2));
    }
}
