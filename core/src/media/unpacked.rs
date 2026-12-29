//! Sounds and pictures as the plain values that some kinds of files hold.

use std::ops::ControlFlow;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::kind::{Family, Kind};

use super::ffmpeg::{self, Input};
use super::picture;

/// How the values lie there, as FFmpeg calls it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum Raw {
    Sound(String),
    /// The lowest line can come first.
    Picture {
        dots: String,
        is_upside_down: bool,
    },
}

const SOUNDS: [&str; 14] = [
    "pcm_u8",
    "pcm_s8",
    "pcm_s16le",
    "pcm_s16be",
    "pcm_s24le",
    "pcm_s24be",
    "pcm_s32le",
    "pcm_s32be",
    "pcm_f32le",
    "pcm_f32be",
    "pcm_f64le",
    "pcm_f64be",
    "pcm_mulaw",
    "pcm_alaw",
];
const DOTS: [&str; 16] = [
    "gray", "ya8", "rgb24", "bgr24", "rgba", "bgra", "bgr0", "gray16le", "gray16be", "rgb48le", "rgb48be", "rgba64le",
    "rgba64be", "cmyk", "rgb565le", "rgb555le",
];

/// How to unpack a result so that the values of its original are found in it. Nothing where that would not help.
pub fn raw_of(original: &Path, from: Kind, to: Kind) -> Result<Option<Raw>> {
    let is_sound = matches!(from, Kind::Wav | Kind::Aiff) && matches!(to.family(), Family::Sound | Family::Video);
    let is_picture = matches!(from, Kind::Bmp | Kind::Tiff) && picture::can_read(to);
    if !is_sound && !is_picture {
        return Ok(None);
    }
    let source = ffmpeg::probe(&Input::whole(original))?;
    Ok(if is_sound {
        source.sounds().next().map(|stream| Raw::Sound(stream.codec.clone()))
    } else {
        source.video().map(|stream| Raw::Picture { dots: stream.pix_fmt.clone(), is_upside_down: from == Kind::Bmp })
    }
    .filter(is_known))
}

/// A recipe can come from a file of somebody else, and FFmpeg is told only what is known here.
fn is_known(raw: &Raw) -> bool {
    match raw {
        Raw::Sound(codec) => SOUNDS.contains(&codec.as_str()),
        Raw::Picture { dots, .. } => DOTS.contains(&dots.as_str()),
    }
}

pub fn write_raw(path: &Path, raw: &Raw, output: &Path) -> Result<()> {
    if !is_known(raw) {
        return Err(Error::Damaged("it asks for something unknown".into()));
    }
    let words = match raw {
        Raw::Sound(codec) => {
            let form = codec.strip_prefix("pcm_").unwrap_or(codec);
            vec!["-map", "0:a:0", "-c:a", codec, "-f", form]
        }
        Raw::Picture { dots, is_upside_down } => {
            let turn: &[&str] = if *is_upside_down { &["-vf", "vflip"] } else { &[] };
            [&["-map", "0:v:0", "-frames:v", "1"], turn, &["-pix_fmt", dots, "-c:v", "rawvideo", "-f", "rawvideo"]].concat()
        }
    };
    ffmpeg::run(&Input::whole(path), &words, Some(output), None, &|_| ControlFlow::Continue(())).map(drop)
}
