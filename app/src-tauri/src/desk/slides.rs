//! One video of several pictures, and what is seen while a sound plays.

use std::path::{Path, PathBuf};

use converter::error::{Error, Result};
use converter::kind::Kind;
use converter::media;
use converter::show::{Show, Slide, show};
use serde::Deserialize;

use super::{Desk, News, One};

/// Pictures for one video, in their order.
#[derive(Deserialize)]
pub struct Slides {
    pictures: Vec<Picture>,
    /// How many seconds each picture is seen that does not say it by itself.
    each: Option<f64>,
    sound: Option<PathBuf>,
    /// Without its ending.
    name: String,
    /// Without one it goes beside the first picture.
    folder: Option<PathBuf>,
    under: Option<u64>,
}

#[derive(Deserialize)]
struct Picture {
    file: PathBuf,
    seconds: Option<f64>,
}

impl Desk {
    /// The place of a failure is that of the picture at fault, or none when it is the sound or the video itself.
    pub fn show(&self, asked: &Slides, tell: &(impl Fn(News) + Sync)) -> News {
        let Slides { pictures, each, sound, name, folder, under } = asked;
        let files: Vec<_> = pictures.iter().map(|picture| picture.file.as_path()).collect();
        let slides: Vec<_> =
            pictures.iter().map(|Picture { file, seconds }| Slide { file: file.clone(), seconds: *seconds }).collect();
        let how = Show { each: *each, sound: sound.as_deref(), limit: *under };
        let one = One { files: &files, name, folder: folder.as_deref(), ending: "mp4" };
        self.make_one(&one, tell, |output, progress| show(&slides, how, output, false, progress))
    }
}

/// What is seen while a sound plays that becomes a video and has no picture given to it, as WebP.
pub fn standing(sound: &Path, longest: u32) -> Result<Vec<u8>> {
    media::look_standing(sound, Kind::of(sound)?.ok_or(Error::Unknown)?, longest)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_failure_is_that_of_the_picture_at_fault() {
        let folder = std::env::temp_dir().join(format!("converthing-slides-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let place = |sound: Option<&str>| {
            let picture = |name: &str| Picture { file: folder.join(name), seconds: Some(1.0) };
            let asked = Slides {
                pictures: ["gone.png", "gone too.png"].map(picture).into(),
                each: None,
                sound: sound.map(|name| folder.join(name)),
                name: "trip".into(),
                folder: None,
                under: None,
            };
            let news = Desk::default().show(&asked, &|_| ());
            assert!(matches!(news, News::Failed { .. }), "{news:?}");
            news.place()
        };
        assert_eq!([place(None), place(Some("gone.wav"))], [0, 2]);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        fs::remove_dir_all(folder).unwrap();
    }
}
