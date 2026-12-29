//! `show`: several pictures into one video or one moving picture.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use converter::media::read_time;
use converter::show::{Show, Slide, pictures_in, show};

use super::{binding, time, weight};

/// Makes one video, or one GIF, WebP, PNG or AVIF that moves, out of several pictures.
#[derive(Parser)]
#[command(name = "converter show")]
struct Options {
    /// The file to make; its ending says what it becomes
    output: PathBuf,
    /// Pictures in their order, or folders of them. One that is seen for another time than the others: `end.png@5`
    #[arg(required = true)]
    pictures: Vec<PathBuf>,
    /// How many seconds each picture is seen. Without it they share the length of the sound, or get 3 in a video and 0.5 in a
    /// moving picture
    #[arg(long, value_name = "SECONDS", value_parser = time)]
    each: Option<f64>,
    /// What plays with a video; the last picture stays until it ends
    #[arg(long, value_name = "FILE")]
    sound: Option<PathBuf>,
    /// The most it may weigh, such as `10MB`
    #[arg(long, value_name = "SIZE", value_parser = weight)]
    under: Option<u64>,
    /// Replace a file of that name
    #[arg(long)]
    overwrite: bool,
}

/// Does the work if the first word asks for it.
pub fn asked(words: &[OsString]) -> Option<ExitCode> {
    if words.get(1)? != "show" {
        return None;
    }
    let options = Options::parse_from(words.get(1..)?);
    Some(binding::tell(made(&options)))
}

fn made(options: &Options) -> binding::Done {
    let mut slides = Vec::new();
    for asked in &options.pictures {
        if asked.is_dir() {
            let pictures = pictures_in(asked).map_err(|error| (asked.clone(), error.to_string()))?;
            slides.extend(pictures.into_iter().map(|file| Slide { file, seconds: None }));
        } else {
            slides.push(slide(asked));
        }
    }
    let how = Show { each: options.each, sound: options.sound.as_deref(), limit: options.under };
    show(&slides, how, &options.output, options.overwrite, &super::show).map_err(|(file, error)| (file, error.to_string()))
}

/// The file, and its time if it has one of its own. A file of that very name comes first.
fn slide(asked: &Path) -> Slide {
    let timed = asked.to_str().filter(|_| !asked.exists()).and_then(|text| text.rsplit_once('@'));
    let timed = timed.and_then(|(file, time)| Some((file, read_time(time)?)));
    timed.map_or_else(
        || Slide { file: asked.to_owned(), seconds: None },
        |(file, seconds)| Slide { file: file.into(), seconds: Some(seconds) },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_may_stand_with_its_time() {
        let read = |text: &str| {
            let Slide { file, seconds } = slide(Path::new(text));
            (file.to_str().unwrap().to_owned(), seconds)
        };
        assert_eq!(read("a.png@1.5"), ("a.png".into(), Some(1.5)));
        assert_eq!(read("a.png@0:02"), ("a.png".into(), Some(2.0)));
        assert_eq!(read("a.png"), ("a.png".into(), None));
        assert_eq!(read("cut@2x.png"), ("cut@2x.png".into(), None));
    }
}
