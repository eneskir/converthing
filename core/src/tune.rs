//! Plays the notes of a MIDI file into a sound. FluidSynth does it with recorded instruments, both in the folder `music` beside
//! this program.

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::ops::ControlFlow;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use crate::error::{Error, Result, damaged};
use crate::kind::Kind;
use crate::media::Progress;
use crate::place::Part;

const PROGRAM: &str = "fluidsynth.exe";
const INSTRUMENTS: &str = "MuseScore_General.sf3";
const RATE: u32 = 48_000;
/// Of a moment: two channels.
const CHANNELS: u16 = 2;

fn room() -> PathBuf {
    let beside = || Some(std::env::current_exe().ok()?.parent()?.join("music"));
    std::env::var_os("CONVERTHING_MUSIC").map(PathBuf::from).or_else(beside).unwrap_or_default()
}

/// How the sound is written: large numbers first, as AIFF has them, or last, as WAV does.
#[derive(Clone, Copy, PartialEq)]
pub enum Form {
    Wav,
    Aiff,
}

/// If it is notes, the sound of them as a file for a moment.
pub fn heard(path: &Path) -> Result<Option<Part>> {
    if Kind::of(path)? != Some(Kind::Midi) {
        return Ok(None);
    }
    let output = std::env::temp_dir().join(format!("converthing-tune-{}", std::process::id()));
    play(path, &output, Form::Wav, &|_| ControlFlow::Continue(())).map(Some)
}

/// Plays the notes into a file beside `output`, as loud as it can be without being cut.
pub fn play(input: &Path, output: &Path, form: Form, progress: Progress) -> Result<Part> {
    const PLAYING: f32 = 0.8;
    let bytes = fs::read(input)?;
    let notes = notes(&bytes)?;
    let seconds = length(notes)?;
    let folder = Part::folder(&output.with_added_extension("tune"))?;
    fs::write(folder.0.join("notes.mid"), notes)?;
    let whole = seconds * f64::from(RATE) * f64::from(CHANNELS) * 4.0;
    perform(&folder.0, whole, &|done| progress(done * PLAYING))?;
    let part = Part::of(&output.with_added_extension("tune"))?;
    level(&folder.0.join("sound.wav"), &part.0, form)?;
    if progress(1.0).is_break() { Err(Error::Stopped) } else { Ok(part) }
}

/// Lets the program write `sound.wav` beside `notes.mid`. It gets their bare names, as it knows only the letters of the language
/// of Windows. `whole` is how many bytes it will be about.
fn perform(folder: &Path, whole: f64, progress: Progress) -> Result<()> {
    const HIDDEN_AND_BEHIND: u32 = 0x0800_0000 | 0x0000_4000;
    const PAUSE: Duration = Duration::from_millis(30);
    // Sounds of long tones end after the last note.
    const LARGEST: f64 = 1.2;
    const TAIL: f64 = 60_000_000.0;
    let parts = [PROGRAM, INSTRUMENTS].map(|name| room().join(name));
    if !parts.iter().all(|part| part.is_file()) {
        return Err(Error::MissingPart("the part that plays notes"));
    }
    let rate = RATE.to_string();
    let mut command = Command::new(&parts[0]);
    command.args(["-q", "-n", "-i", "-g", "0.4", "-r", &rate, "-F", "sound.wav", "-T", "wav", "-O", "float"]);
    // Only the instruments that are heard are read, and none falls silent for the next.
    command.args(["-o", "synth.dynamic-sample-loading=1", "-o", "synth.polyphony=1024"]).arg(&parts[1]).arg("notes.mid");
    command.current_dir(folder).creation_flags(HIDDEN_AND_BEHIND);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = command.spawn()?;
    tether::tie(&child)?;
    let sound = folder.join("sound.wav");
    let stop = |child: &mut std::process::Child, error| {
        child.kill()?;
        child.wait()?;
        Err(error)
    };
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() { Ok(()) } else { Err(Error::Broken) };
        }
        let done = fs::metadata(&sound).map_or(0, |about| about.len()) as f64;
        if done > whole * LARGEST + TAIL {
            return stop(&mut child, Error::Broken);
        }
        if progress((done / whole.max(1.0)).min(1.0) as f32).is_break() {
            return stop(&mut child, Error::Stopped);
        }
        thread::sleep(PAUSE);
    }
}

/// Writes the same sound with 24 bits, its loudest moment just below the most.
fn level(sound: &Path, output: &Path, form: Form) -> Result<()> {
    /// One decibel is left, as other kinds of sound become a little louder between two moments.
    const MOST: f32 = 0.891;
    const SILENT: f32 = 1e-5;
    const STEPS: f32 = 8_388_607.0;
    let mut file = BufReader::with_capacity(1 << 20, File::open(sound)?);
    let (begin, length) = values(&mut file)?;
    let mut each = |act: &mut dyn FnMut(f32) -> Result<()>| -> Result<()> {
        file.seek(SeekFrom::Start(begin))?;
        let mut value = [0; 4];
        for _ in 0..length / 4 {
            file.read_exact(&mut value)?;
            act(f32::from_le_bytes(value))?;
        }
        Ok(())
    };
    let mut loudest = 0.0_f32;
    each(&mut |value| {
        loudest = loudest.max(value.abs());
        Ok(())
    })?;
    if loudest < SILENT {
        return Err(Error::Lacks("sound"));
    }
    let mut out = BufWriter::with_capacity(1 << 20, File::create(output)?);
    out.write_all(&head(form, u32::try_from(length / 4 * 3).map_err(|_| too_long())?))?;
    each(&mut |value| {
        let step = (value / loudest * MOST * STEPS).round() as i32;
        let bytes = step.to_le_bytes();
        Ok(match form {
            Form::Wav => out.write_all(&bytes[..3]),
            Form::Aiff => out.write_all(&[bytes[2], bytes[1], bytes[0]]),
        }?)
    })?;
    // It has to be of even length.
    if length / 4 % 2 == 1 {
        out.write_all(&[0])?;
    }
    out.flush()?;
    Ok(())
}

/// Where the values of a WAV begin, and how many bytes they are.
fn values(file: &mut (impl Read + Seek)) -> Result<(u64, u64)> {
    let end = file.seek(SeekFrom::End(0))?;
    let mut at = 12;
    while at + 8 <= end {
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0; 8];
        file.read_exact(&mut head)?;
        let length = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
        if &head[..4] == b"data" {
            return Ok((at + 8, length.min(end - at - 8)));
        }
        at += 8 + length + length % 2;
    }
    Err(Error::Broken)
}

/// What stands before `length` bytes of sound.
fn head(form: Form, length: u32) -> Vec<u8> {
    const BYTES: u16 = 3;
    let frame = CHANNELS * BYTES;
    let mut out = Vec::new();
    match form {
        Form::Wav => {
            out.extend(b"RIFF");
            out.extend((length + length % 2 + 36).to_le_bytes());
            out.extend(b"WAVEfmt \x10\0\0\0\x01\0");
            out.extend(CHANNELS.to_le_bytes());
            out.extend(RATE.to_le_bytes());
            out.extend((RATE * u32::from(frame)).to_le_bytes());
            out.extend(frame.to_le_bytes());
            out.extend((BYTES * 8).to_le_bytes());
            out.extend(b"data");
            out.extend(length.to_le_bytes());
        }
        Form::Aiff => {
            out.extend(b"FORM");
            out.extend((length + length % 2 + 46).to_be_bytes());
            out.extend(b"AIFFCOMM\0\0\0\x12");
            out.extend(CHANNELS.to_be_bytes());
            out.extend((length / u32::from(frame)).to_be_bytes());
            out.extend((BYTES * 8).to_be_bytes());
            // The rate as a number of 80 bits: 48000 is its highest bit moved by 15.
            out.extend((16_383_u16 + 15).to_be_bytes());
            out.extend((u64::from(RATE) << 48).to_be_bytes());
            out.extend(b"SSND");
            out.extend((length + 8).to_be_bytes());
            out.extend([0; 8]);
        }
    }
    out
}

fn too_long() -> Error {
    Error::Unsupported("music of more than two hours".into())
}

/// The notes alone: Windows wraps them once more.
fn notes(bytes: &[u8]) -> Result<&[u8]> {
    let notes = if bytes.starts_with(b"RIFF") {
        bytes.windows(4).take(4096).position(|name| name == b"MThd").map_or(&[][..], |at| &bytes[at..])
    } else {
        bytes
    };
    if notes.starts_with(b"MThd") { Ok(notes) } else { damaged("there are no notes in it") }
}

/// How many seconds the music of a file is long.
pub fn seconds(path: &Path) -> Result<f64> {
    length(notes(&fs::read(path)?)?)
}

/// The same for notes: the last event of the longest track, at the speeds that they tell.
fn length(notes: &[u8]) -> Result<f64> {
    const LONGEST: f64 = 7200.0;
    /// Two beats a second, unless the notes say otherwise.
    const USUAL: u32 = 500_000;
    let mut chunks = Reader(notes);
    let head = chunks.chunk().map_or(&[][..], |(_, head)| head);
    let Some([_, _, _, _, high, low]) = head.first_chunk::<6>() else { return damaged("its head is not whole") };
    let mut speeds = vec![(0_u64, USUAL)];
    let (mut last, mut count) = (0, 0);
    while let Some((name, track)) = chunks.chunk() {
        if name == *b"MTrk" {
            let (end, sounds) = track_of(track, &mut speeds);
            last = last.max(end);
            count += sounds;
        }
    }
    if count == 0 {
        return Err(Error::Lacks("sound"));
    }
    let seconds = if high & 0x80 != 0 {
        // So many pictures of a film a second, and so many parts of each.
        last as f64 / (f64::from((*high as i8).unsigned_abs()) * f64::from((*low).max(1)))
    } else {
        let beat = f64::from(u16::from_be_bytes([*high, *low]).max(1));
        speeds.sort_by_key(|&(at, _)| at);
        let ends = speeds.iter().skip(1).map(|&(at, _)| at).chain([last]);
        speeds
            .iter()
            .zip(ends)
            .map(|(&(at, speed), end)| end.min(last).saturating_sub(at) as f64 / beat * f64::from(speed) / 1e6)
            .sum()
    };
    if seconds > LONGEST { Err(too_long()) } else { Ok(seconds) }
}

/// When the last event of a track is and how many notes it has. Puts what it says of the speed to `speeds`.
fn track_of(track: &[u8], speeds: &mut Vec<(u64, u32)>) -> (u64, usize) {
    const SPEED: u8 = 0x51;
    let mut track = Reader(track);
    let (mut at, mut count, mut running) = (0_u64, 0, 0_u8);
    // What is broken off ends there.
    let mut event = || -> Option<()> {
        let pause = track.number()?;
        let first = *track.0.first()?;
        if first & 0x80 != 0 {
            running = first;
            track.take(1)?;
        }
        match running {
            0xFF => {
                let kind = track.take(1)?[0];
                let length = track.number()? as usize;
                let told = track.take(length)?;
                at += u64::from(pause);
                if let (SPEED, [one, two, three]) = (kind, told) {
                    speeds.push((at, u32::from_be_bytes([0, *one, *two, *three])));
                }
            }
            0xF0 | 0xF7 => {
                let length = track.number()? as usize;
                track.take(length)?;
                at += u64::from(pause);
            }
            0x80..0xF0 => {
                let is_short = matches!(running & 0xF0, 0xC0 | 0xD0);
                let told = track.take(if is_short { 1 } else { 2 })?;
                at += u64::from(pause);
                count += usize::from(running & 0xF0 == 0x90 && told[1] > 0);
            }
            _ => return None,
        }
        Some(())
    };
    while event().is_some() {}
    (at, count)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    /// The name of the next part and what is in it, as far as it is there.
    fn chunk(&mut self) -> Option<([u8; 4], &'a [u8])> {
        let name = self.take(4)?.try_into().ok()?;
        let length = u32::from_be_bytes(self.take(4)?.try_into().ok()?) as usize;
        Some((name, self.take(length.min(self.0.len()))?))
    }

    /// Seven bits in each byte, the highest says whether another follows.
    fn number(&mut self) -> Option<u32> {
        let mut number = 0;
        for _ in 0..4 {
            let byte = self.take(1)?[0];
            number = number << 7 | u32::from(byte & 0x7F);
            if byte & 0x80 == 0 {
                return Some(number);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(tracks: &[&[u8]]) -> Vec<u8> {
        let mut out = b"MThd\0\0\0\x06\0\x01\0\x02\0\x60".to_vec();
        for track in tracks {
            out.extend(b"MTrk");
            out.extend((track.len() as u32).to_be_bytes());
            out.extend(*track);
        }
        out
    }

    #[test]
    fn the_length_follows_the_speed() {
        // A beat is 96 parts. After two beats of half a second, one of a whole one.
        let speeds = b"\x81\x40\xFF\x51\x03\x0F\x42\x40\x00\xFF\x2F\x00";
        let notes = b"\x00\x90\x3C\x40\x81\x40\x3C\x00\x60\x80\x3C\x40\x00\xFF\x2F\x00";
        assert_eq!(length(&file(&[speeds, notes])).unwrap(), 2.0);
        assert_eq!(length(&file(&[&notes[..5]])).unwrap(), 0.0);
    }

    #[test]
    fn without_notes_there_is_no_sound() {
        assert!(matches!(length(&file(&[b"\x00\xFF\x2F\x00"])), Err(Error::Lacks("sound"))));
        assert!(length(b"MThd\0\0").is_err());
        assert!(notes(b"RIFF\0\0\0\0RMIDdata").is_err());
        assert_eq!(notes(b"RIFF\0\0\0\0RMIDdata\0\0\0\0MThd").unwrap(), b"MThd");
    }

    #[test]
    fn what_never_ends_is_refused() {
        let mut track = b"\x00\x90\x3C\x40".to_vec();
        for _ in 0..40 {
            track.extend(b"\xFF\xFF\xFF\x7F\x90\x3C\x00");
        }
        assert!(matches!(length(&file(&[&track])), Err(Error::Unsupported(_))));
    }
}
