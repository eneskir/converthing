//! Hands over the pictures of a video or of a moving picture, one after the other.

use std::ops::ControlFlow;

use crate::error::{Error, Result};

use super::dots::Pams;
use super::ffmpeg::{self, Input};

/// `take` gets each picture that these filters leave as a PAM, and its number. Returns what FFmpeg complained about.
pub fn each(input: &Input, filters: &[String], take: &mut dyn FnMut(usize, &[u8]) -> Result<()>) -> Result<Option<String>> {
    const EACH: [&str; 7] = ["-fps_mode", "passthrough", "-c:v", "pam", "-f", "image2pipe", "pipe:1"];
    let words: Vec<_> = filters.iter().map(String::as_str).chain(EACH).collect();
    let (mut pams, mut number, mut fault) = (Pams::default(), 0, None);
    let mut put = |part: &[u8]| -> Result<()> {
        pams.put(part).ok_or(Error::NoMemory)?;
        while let Some(pam) = pams.next_whole() {
            take(number, pam)?;
            number += 1;
        }
        Ok(())
    };
    let complaint = ffmpeg::stream(input, &words, &mut |part| match put(part) {
        Ok(()) => ControlFlow::Continue(()),
        Err(error) => {
            fault = Some(error);
            ControlFlow::Break(())
        }
    });
    fault.map_or(complaint, Err)
}
