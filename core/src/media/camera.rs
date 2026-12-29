//! Pictures as the sensor of a camera saw them. LibRaw makes colours of them; they follow the picture that the camera keeps
//! beside them, so that the result looks as it did there. Its programs lie in the folder `cameras` beside this one.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::place::Part;

use super::camera_notes;
use super::dots::Dots;
use super::ffmpeg;
use super::labels::Labels;
use super::picture::{CUT, Picture};

const MAKER: &str = "dcraw_emu.exe";
const FINDER: &str = "simple_dcraw.exe";
const MEASURER: &str = "raw-identify.exe";
/// How the file is called while it is worked on: the programs know only the letters of the language of Windows.
const PHOTO: &str = "photo.raw";
pub const ONLY_BESIDE: &str =
    "the sensor data could not be read, so this is the finished picture that the camera stored in the file";

fn room() -> PathBuf {
    let beside = || Some(std::env::current_exe().ok()?.parent()?.join("cameras"));
    std::env::var_os("CONVERTHING_CAMERAS").map(PathBuf::from).or_else(beside).unwrap_or_default()
}

/// A picture in the colours of a screen.
pub struct Developed {
    /// Two bytes for each number.
    pub pam: Vec<u8>,
    pub longest: u32,
    /// With what the camera wrote down.
    pub labels: Labels,
    pub complaint: Option<String>,
    /// Only the picture beside it was there.
    pub is_beside: bool,
}

/// Makes the picture. `is_fine`: with two bytes for each number, else with one.
pub fn develop(path: &Path, is_fine: bool) -> Result<Developed> {
    const DAMAGED: [&str; 3] = ["nexpected end of file", "orrupt", "data error"];
    let folder = opened(path)?;
    let beside = beside(&folder.0)?;
    let turn = Turn::wait();
    // As bright as the sensor saw it where the camera shows how bright it has to be.
    let own = if beside.is_some() { "-W" } else { "-w" };
    let orders = ["-w", own, "-H", "2", "-q", "3", "-6", "-o", "1", "-g", "2.4", "12.92", "-Z", "made.ppm", PHOTO];
    let said = run(&folder.0, MAKER, &orders)?;
    let made = fs::read(folder.0.join("made.ppm")).ok().and_then(|made| Dots16::of_ppm(&made));
    drop(turn);
    let mut labels = beside.as_ref().map(|(_, labels)| labels.clone()).unwrap_or_default();
    // The file itself often tells more than the picture beside it, such as the lens and the place.
    labels.camera = camera_notes::written(&fs::read(folder.0.join(PHOTO))?).or(labels.camera);
    let Some(mut made) = made else {
        let (picture, _) = beside.ok_or(Error::Broken)?;
        let pam = taken(&picture, "format=rgb24")?;
        let longest = Dots::read(&pam).map_or(0, |dots| dots.width.max(dots.height)) as u32;
        return Ok(Developed { pam, longest, labels, complaint: None, is_beside: true });
    };
    if let Some((picture, _)) = &beside {
        // Without it the picture is only darker than it could be.
        let shown = taken(picture, &format!("{},format=rgb24", super::sight::smaller(SMALL as u32)))?;
        if let Some(shown) = Dots::read(&shown) {
            made.follow(&shown);
        }
    }
    made.sharpen();
    let complaint = DAMAGED.iter().any(|sign| said.contains(sign)).then(|| CUT.to_owned());
    Ok(Developed { longest: made.width.max(made.height) as u32, pam: made.pam(is_fine), labels, complaint, is_beside: false })
}

/// Leave to develop a picture, given back at the end.
struct Turn;

static WORKING: Mutex<usize> = Mutex::new(0);
static DONE: Condvar = Condvar::new();

impl Turn {
    fn wait() -> Self {
        /// Each takes up to a gigabyte.
        const MOST: usize = 3;
        let working = WORKING.lock().unwrap_or_else(PoisonError::into_inner);
        *DONE.wait_while(working, |working| *working >= MOST).unwrap_or_else(PoisonError::into_inner) += 1;
        Self
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *WORKING.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        DONE.notify_one();
    }
}

/// How large the picture will be, and the one that the camera kept beside it.
pub fn seen(path: &Path, to: Kind) -> Result<((u32, u32), Option<Picture<'static>>)> {
    let folder = opened(path)?;
    let beside = beside_as(&folder.0, to)?.map(|(picture, _)| picture);
    let size = size_in(&folder.0).or_else(|error| beside.as_ref().map_or(Err(error), Picture::size))?;
    Ok((size, beside))
}

pub fn size(path: &Path) -> Result<(u32, u32)> {
    seen(path, Kind::Bmp).map(|(size, _)| size)
}

fn opened(path: &Path) -> Result<Part> {
    let folder = Part::folder(&std::env::temp_dir().join(format!("converthing-camera-{}", std::process::id())))?;
    let photo = folder.0.join(PHOTO);
    // The same file under another name where it lies on the same disk.
    fs::hard_link(path, &photo).or_else(|_| fs::copy(path, &photo).map(|_| ()))?;
    Ok(folder)
}

fn size_in(folder: &Path) -> Result<(u32, u32)> {
    let said = run(folder, MEASURER, &["-v", PHOTO])?;
    // Upright.
    let told = said.lines().find_map(|line| line.strip_prefix("Output size:")?.split_once('x'));
    let size = told.and_then(|(width, height)| Some((width.trim().parse().ok()?, height.trim().parse().ok()?)));
    size.filter(|&(width, height)| width > 0 && height > 0).ok_or(Error::Broken)
}

fn beside(folder: &Path) -> Result<Option<(Picture<'static>, Labels)>> {
    // One without room for a profile, so that its colours become those of a screen.
    beside_as(folder, Kind::Bmp)
}

fn beside_as(folder: &Path, to: Kind) -> Result<Option<(Picture<'static>, Labels)>> {
    run(folder, FINDER, &["-e", PHOTO])?;
    let found = [("jpg", Kind::Jpeg), ("ppm", Kind::Ppm), ("pgm", Kind::Ppm)]
        .map(|(ending, kind)| (folder.join(format!("{PHOTO}.thumb.{ending}")), kind))
        .into_iter()
        .find(|(file, _)| file.is_file());
    let (data, kind) = match found {
        Some((file, kind)) => (fs::read(file)?, kind),
        None => match camera_notes::ready(&fs::read(folder.join(PHOTO))?) {
            Some(data) => (data, Kind::Jpeg),
            None => return Ok(None),
        },
    };
    let labels = Labels { profile: None, ..Labels::read(kind, &data) };
    Ok(Picture::in_memory(data, kind, to).ok().map(|picture| (picture, labels)))
}

fn taken(picture: &Picture, steps: &str) -> Result<Vec<u8>> {
    let steps = format!("{},{steps}[o]", picture.inlet());
    let words = ["-filter_complex", &steps, "-map", "[o]", "-frames:v", "1", "-c:v", "pam", "-f", "image2pipe", "pipe:1"];
    Ok(ffmpeg::take(&picture.input(), &words)?.0)
}

/// What the program said. It is hidden and gives way to all others.
fn run(folder: &Path, program: &str, orders: &[&str]) -> Result<String> {
    const HIDDEN_AND_BEHIND: u32 = 0x0800_0000 | 0x0000_4000;
    const PAUSE: Duration = Duration::from_millis(5);
    /// The largest pictures take less than one.
    const LONGEST: Duration = Duration::from_mins(5);
    const MOST_SAID: usize = 1 << 16;
    let program = room().join(program);
    if !program.is_file() || !program.with_file_name("libraw.dll").is_file() {
        return Err(Error::MissingPart("the part that reads pictures of cameras"));
    }
    let said = folder.join("said.txt");
    let file = fs::File::create(&said)?;
    let mut command = Command::new(program);
    command.args(orders).current_dir(folder).creation_flags(HIDDEN_AND_BEHIND);
    command.stdin(Stdio::null()).stdout(file.try_clone()?).stderr(file);
    let mut child = command.spawn()?;
    tether::tie(&child)?;
    let begin = Instant::now();
    while child.try_wait()?.is_none() {
        if begin.elapsed() > LONGEST {
            child.kill()?;
            child.wait()?;
            return Err(Error::Broken);
        }
        thread::sleep(PAUSE);
    }
    let said = fs::read(said)?;
    Ok(String::from_utf8_lossy(&said[..said.len().min(MOST_SAID)]).into_owned())
}

/// Red, green and blue of each dot, from the top.
struct Dots16 {
    width: usize,
    height: usize,
    dots: Vec<[u16; 3]>,
}

/// So many dots along the longer side tell how bright and how colourful a picture is.
const SMALL: usize = 512;

impl Dots16 {
    fn of_ppm(data: &[u8]) -> Option<Self> {
        let mut words = data.splitn(4, |sign| sign.is_ascii_whitespace());
        let mark = words.next()?;
        let mut number = || std::str::from_utf8(words.next()?).ok()?.parse::<usize>().ok();
        let (width, height) = (number()?, number()?);
        let rest = words.next()?;
        let rest = rest.strip_prefix(b"65535\n")?;
        let count = if mark == b"P6" { 3 } else { 1 };
        let rest = rest.get(..width.checked_mul(height)?.checked_mul(count * 2)?)?;
        let value = |pair: &[u8]| u16::from_be_bytes([pair[0], pair[1]]);
        let dot = |dot: &[u8]| if count == 3 { [value(dot), value(&dot[2..]), value(&dot[4..])] } else { [value(dot); 3] };
        let dots: Vec<_> = rest.chunks_exact(count * 2).map(dot).collect();
        (!dots.is_empty()).then_some(Self { width, height, dots })
    }

    fn pam(&self, is_fine: bool) -> Vec<u8> {
        let most = if is_fine { 65535 } else { 255 };
        let head = format!("P7\nWIDTH {}\nHEIGHT {}\nDEPTH 3\nMAXVAL {most}\nTUPLTYPE RGB\nENDHDR\n", self.width, self.height);
        let mut out = head.into_bytes();
        out.reserve(self.dots.len() * if is_fine { 6 } else { 3 });
        let values = self.dots.iter().flatten();
        if is_fine {
            out.extend(values.flat_map(|value| value.to_be_bytes()));
        } else {
            out.extend(values.map(|&value| ((u32::from(value) + 128) / 257) as u8));
        }
        out
    }

    /// The means of squares, so that noise and sharpness count as little as in the other small picture.
    fn small(&self) -> Vec<[u16; 3]> {
        let side = self.width.max(self.height).div_ceil(SMALL);
        let (across, down) = ((self.width / side).max(1), (self.height / side).max(1));
        let mean = |x: usize, y: usize| {
            let (mut sum, mut count) = ([0_u64; 3], 0);
            for row in y * side..((y + 1) * side).min(self.height) {
                for dot in &self.dots[row * self.width + x * side..row * self.width + ((x + 1) * side).min(self.width)] {
                    (0..3).for_each(|n| sum[n] += u64::from(dot[n]));
                    count += 1;
                }
            }
            sum.map(|sum| (sum / count.max(1)) as u16)
        };
        (0..down).flat_map(|y| (0..across).map(move |x| (x, y))).map(|(x, y)| mean(x, y)).collect()
    }

    /// Makes edges a little clearer, as every camera does: a sensor sees each colour only at some of the dots. What is no more
    /// than noise stays as it is.
    fn sharpen(&mut self) {
        const SHARE: f32 = 0.7;
        const MOST: f32 = 5000.0;
        /// One step of a screen, and three.
        const NOISE: [i32; 2] = [257, 771];
        const SPREAD: [u32; 5] = [1, 4, 6, 4, 1];
        const EVERY: usize = 97;
        let (width, height) = (self.width, self.height);
        let lights: Vec<u16> = self.dots.iter().map(|&[red, green, blue]| light(red, green, blue)).collect();
        // Beyond the edge lies the last one again.
        let near = |at: usize, step: usize, count: usize| (at + step).saturating_sub(2).min(count - 1);
        let across = |at: usize| {
            let (x, row) = (at % width, at - at % width);
            let sum: u32 = (0..5).map(|step| SPREAD[step] * u32::from(lights[row + near(x, step, width)])).sum();
            (sum / 16) as u16
        };
        let soft: Vec<u16> = (0..lights.len()).map(across).collect();
        let apart = |at: usize| {
            let (x, y) = (at % width, at / width);
            let sum: u32 = (0..5).map(|step| SPREAD[step] * u32::from(soft[near(y, step, height) * width + x])).sum();
            i32::from(lights[at]) - (sum / 16) as i32
        };
        let mut some: Vec<i32> = (0..lights.len()).step_by(EVERY).map(|at| apart(at).abs()).collect();
        let middle = some.len() / 2;
        let noise = *some.select_nth_unstable(middle).1;
        let noise = noise.clamp(NOISE[0], NOISE[1]);
        for (at, dot) in self.dots.iter_mut().enumerate() {
            let apart = apart(at);
            let clear = (apart.abs() - noise).max(0) * apart.signum();
            if clear != 0 {
                let more = (clear as f32 * SHARE).clamp(-MOST, MOST) as i32;
                *dot = dot.map(|part| (i32::from(part) + more).clamp(0, 65535) as u16);
            }
        }
    }

    /// Makes it as bright and as colourful as the picture that the camera shows of it.
    fn follow(&mut self, shown: &Dots) {
        let ours = self.small();
        let theirs: Vec<[u16; 3]> = (0..shown.height)
            .flat_map(|y| (0..shown.width).map(move |x| (x, y)))
            .map(|(x, y)| shown.colours(x, y).map(|part| (part * 257.0) as u16))
            .collect();
        if ours.is_empty() || theirs.is_empty() {
            return;
        }
        // One for all where the camera was set to shades of grey: colours are what makes it worth to take the raw picture.
        let curves = if is_grey(&theirs) {
            let light = |dots: &[[u16; 3]]| dots.iter().map(|&[r, g, b]| light(r, g, b)).collect();
            vec![curve(light(&ours), light(&theirs)); 3]
        } else {
            let one = |dots: &[[u16; 3]], n: usize| dots.iter().map(|dot| dot[n]).collect();
            (0..3).map(|n| curve(one(&ours, n), one(&theirs, n))).collect()
        };
        for dot in &mut self.dots {
            (0..3).for_each(|n| dot[n] = curves[n][usize::from(dot[n])]);
        }
    }
}

fn light(red: u16, green: u16, blue: u16) -> u16 {
    ((u32::from(red) * 2 + u32::from(green) * 7 + u32::from(blue)) / 10) as u16
}

fn is_grey(dots: &[[u16; 3]]) -> bool {
    const LITTLE: u64 = 400;
    let apart = |dot: &[u16; 3]| u64::from(dot.iter().max().unwrap_or(&0) - dot.iter().min().unwrap_or(&0));
    dots.iter().map(apart).sum::<u64>() / (dots.len() as u64) < LITTLE
}

/// What each number has to become so that as many are dark and bright in the one as in the other.
fn curve(mut ours: Vec<u16>, mut theirs: Vec<u16>) -> Vec<u16> {
    const STEPS: usize = 96;
    /// Closer ones would only copy the noise.
    const APART: f64 = 200.0;
    const MOST: f64 = 65535.0;
    ours.sort_unstable();
    theirs.sort_unstable();
    let mean = |all: &[u16], step: usize| {
        let (from, to) = (step * all.len() / STEPS, ((step + 1) * all.len() / STEPS).min(all.len()));
        let part = &all[from.min(all.len() - 1)..to.max(from + 1).min(all.len())];
        part.iter().map(|&value| f64::from(value)).sum::<f64>() / part.len().max(1) as f64
    };
    let mut points = vec![(0.0, 0.0)];
    for step in 0..STEPS {
        let (from, to) = (mean(&ours, step), mean(&theirs, step));
        let last = points[points.len() - 1];
        if from > last.0 + APART && from < MOST - APART {
            points.push((from, to.max(last.1)));
        }
    }
    // What is brighter than nearly all of it goes on as steeply as before, up to white.
    let last = points[points.len() - 1];
    let before = points[points.len().saturating_sub(9)];
    let steep = if last.0 > before.0 { (last.1 - before.1) / (last.0 - before.0) } else { 1.0 };
    points.push((MOST, (last.1 + (MOST - last.0) * steep.max(0.2)).clamp(last.1, MOST)));
    let mut at = 0;
    (0..=u16::MAX)
        .map(|value| {
            let value = f64::from(value);
            while at + 2 < points.len() && value > points[at + 1].0 {
                at += 1;
            }
            let [(from, low), (to, high)] = [points[at], points[at + 1]];
            (low + (high - low) * (value - from) / (to - from)).round().clamp(0.0, MOST) as u16
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_leads_one_picture_to_the_other() {
        let ours: Vec<u16> = (0..20_000).map(|n| (n * 2) as u16).collect();
        let theirs: Vec<u16> = ours.iter().map(|&value| ((f64::from(value) / 40_000.0).sqrt() * 60_000.0) as u16).collect();
        let curve = curve(ours.clone(), theirs.clone());
        for at in [2000, 5000, 10_000, 19_000] {
            assert!(curve[usize::from(ours[at])].abs_diff(theirs[at]) < 500, "{at}");
        }
        assert!(curve.is_sorted());
        assert_eq!(curve[0], 0);
    }

    #[test]
    fn edges_become_clearer_and_faint_steps_stay() {
        let picture = |low: u16, high: u16| {
            let dots = (0..200).map(|at| [if at % 20 < 10 { low } else { high }; 3]).collect();
            let mut picture = Dots16 { width: 20, height: 10, dots };
            picture.sharpen();
            picture.dots[100..120].iter().map(|dot| dot[0]).collect::<Vec<_>>()
        };
        let row = picture(20_000, 30_000);
        assert!(row[9] < 20_000 && row[10] > 30_000);
        assert_eq!((row[0], row[19]), (20_000, 30_000));
        assert!(picture(20_000, 20_200).iter().all(|value| [20_000, 20_200].contains(value)));
    }

    #[test]
    fn a_picture_of_one_colour_does_no_harm() {
        let curve = curve(vec![30_000; 50], vec![40_000; 9]);
        assert!(curve.is_sorted() && curve[30_000].abs_diff(40_000) < 500);
    }

    #[test]
    fn dots_are_read_and_written() {
        let dots = Dots16::of_ppm(b"P6\n1 2\n65535\n\x01\x02\x03\x04\x05\x06\0\0\xFF\xFF\0\0").unwrap();
        assert_eq!(dots.dots, [[0x102, 0x304, 0x506], [0, 0xFFFF, 0]]);
        assert!(dots.pam(true).ends_with(b"ENDHDR\n\x01\x02\x03\x04\x05\x06\0\0\xFF\xFF\0\0"));
        assert!(dots.pam(false).ends_with(b"ENDHDR\n\x01\x03\x05\0\xFF\0"));
        assert!(Dots16::of_ppm(b"P6\n9 9\n65535\nshort").is_none());
    }
}
