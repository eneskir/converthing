//! The voices of Windows.

use std::io;

use serde::Serialize;
use windows::Media::SpeechSynthesis::{SpeechAppendedSilence, SpeechSynthesizer, VoiceInformation};
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::E_FAIL;
use windows::core;

use crate::aside::{self, Aside};
use crate::error::{Error, Result, damaged};
use crate::subtitles::tongue;

/// A sound as single numbers, and how many of them play in a second.
pub struct Sound {
    pub samples: Vec<i16>,
    pub rate: u32,
}

fn fault(error: core::Error) -> Error {
    Error::Io(io::Error::other(error.message()))
}

/// The voice that is set in Windows, and then all of them.
fn voices() -> Result<Vec<VoiceInformation>> {
    let all = || Ok(std::iter::once(SpeechSynthesizer::DefaultVoice()?).chain(SpeechSynthesizer::AllVoices()?).collect());
    all().map_err(fault)
}

fn name(voice: &VoiceInformation) -> Result<String> {
    Ok(voice.DisplayName().map_err(fault)?.to_string())
}

/// A voice for a person to choose.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Voice {
    pub name: String,
    /// Such as `tr-TR`.
    pub language: String,
}

/// All voices that can read out, each once.
pub fn all() -> Result<Vec<Voice>> {
    let told =
        |voice: &VoiceInformation| Ok(Voice { name: name(voice)?, language: voice.Language().map_err(fault)?.to_string() });
    voices()?.iter().skip(1).map(told).collect()
}

/// The name of the voice that reads this language, `tr` or `en-GB`. With no language it is the one that is set in Windows.
pub fn of_language(language: Option<&str>) -> Result<String> {
    let voices = voices()?;
    let Some(language) = language else { return name(&voices[0]) };
    let short = |name: &str| name.split(['-', '_']).next().unwrap_or(name).to_lowercase();
    let suits = |voice: &VoiceInformation, is_whole: bool| {
        let own = voice.Language().map(|own| own.to_string()).unwrap_or_default();
        if is_whole { own.eq_ignore_ascii_case(language) } else { short(&own) == short(language) }
    };
    let found = [true, false].into_iter().find_map(|is_whole| voices.iter().find(|voice| suits(voice, is_whole)));
    name(found.ok_or_else(|| Error::NoVoice(tongue::word(&short(language))))?)
}

/// The whole name of the voice that somebody named, such as «Zira».
pub fn named(wanted: &str) -> Result<String> {
    let names = voices()?.iter().skip(1).map(name).collect::<Result<Vec<_>>>()?;
    let found = names.iter().find(|known| known.to_lowercase().contains(&wanted.trim().to_lowercase()));
    found.cloned().ok_or_else(|| Error::OtherVoices(names.join(", ")))
}

/// Has texts read out by a helper, and by another one where that broke off.
pub struct Teller<'a> {
    voice: &'a str,
    helper: Option<Aside>,
}

impl<'a> Teller<'a> {
    pub fn new(voice: &'a str) -> Self {
        Self { voice, helper: None }
    }

    pub fn say(&mut self, text: &str) -> Result<Sound> {
        const TRIES: usize = 4;
        let mut tries = 0;
        let wave = loop {
            tries += 1;
            let said = match &self.helper {
                Some(helper) => helper.say(self.voice, text),
                None => Aside::new().and_then(|helper| self.helper.insert(helper).say(self.voice, text)),
            };
            match said {
                Ok(wave) => break wave,
                Err(error) => {
                    self.helper = None;
                    match aside::fault(&error) {
                        Some(Error::Broken) if tries < TRIES => {}
                        Some(own) => return Err(own),
                        None => return Err(fault(error)),
                    }
                }
            }
        };
        of_wave(&wave).map_or_else(|| damaged("Windows gave a sound of another kind"), Ok)
    }
}

/// Somebody who reads out.
pub struct Reader(SpeechSynthesizer);

impl Reader {
    pub fn new(voice: &str) -> core::Result<Self> {
        let own = SpeechSynthesizer::AllVoices()?.into_iter().find(|one| one.DisplayName().is_ok_and(|name| name == voice));
        let reader = SpeechSynthesizer::new()?;
        reader.SetVoice(&own.ok_or(E_FAIL)?)?;
        // How long it is quiet between two parts is told by the document.
        reader.Options()?.SetAppendedSilence(SpeechAppendedSilence::Min)?;
        Ok(Self(reader))
    }

    /// The sound as a WAV file.
    pub fn read(&self, text: &str) -> core::Result<Vec<u8>> {
        let made = self.0.SynthesizeTextToStreamAsync(&text.into())?.join()?;
        // The sound of one part of a text is far smaller than this number can tell.
        let size = made.Size()? as u32;
        let reader = DataReader::CreateDataReader(&made.GetInputStreamAt(0)?)?;
        reader.LoadAsync(size)?.join()?;
        let mut wave = vec![0; size as usize];
        reader.ReadBytes(&mut wave)?;
        // Else it stays until the program ends.
        made.Close()?;
        Ok(wave)
    }
}

/// What Windows gives: numbers of two bytes for one ear.
fn of_wave(wave: &[u8]) -> Option<Sound> {
    let mut rest = wave.strip_prefix(b"RIFF")?.get(8..)?;
    let mut rate = None;
    loop {
        let (name, size) = (rest.get(..4)?, u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?) as usize);
        let body = &rest[8..];
        match name {
            b"fmt " => {
                let of = |at: usize| Some(u16::from_le_bytes(body.get(at..at + 2)?.try_into().ok()?));
                if (of(2)?, of(14)?) != (1, 16) {
                    return None;
                }
                rate = Some(u32::from_le_bytes(body.get(4..8)?.try_into().ok()?)).filter(|&rate| rate > 0);
            }
            b"data" => {
                let body = &body[..size.min(body.len())];
                let samples = body.as_chunks::<2>().0.iter().map(|&two| i16::from_le_bytes(two)).collect();
                return Some(Sound { samples, rate: rate? });
            }
            _ => {}
        }
        rest = body.get(size + size % 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_of_windows_is_taken_apart() {
        let form =
            [&1u16.to_le_bytes()[..], &1u16.to_le_bytes(), &22050u32.to_le_bytes(), &44100u32.to_le_bytes(), &[2, 0, 16, 0]]
                .concat();
        let part = |name: &[u8], body: &[u8]| [name, &(body.len() as u32).to_le_bytes(), body].concat();
        let body = [&b"WAVE"[..], &part(b"fmt ", &form), &part(b"LIST", b"abcd"), &part(b"data", &[1, 0, 255, 255])].concat();
        let sound = of_wave(&part(b"RIFF", &body)).unwrap();
        assert_eq!((sound.rate, &sound.samples[..]), (22050, &[1, -1][..]));
        assert!(of_wave(b"RIFFabcdWAVE").is_none() && of_wave(b"").is_none());
    }
}
