//! Prints what the window shows of a file, for `bench/test_look.py`: look <file> <longest side> <picture to write>

use std::path::PathBuf;

use converter::kind::Kind;
use converter::media::{Sight, look, measure};

fn main() -> Result<(), converter::error::Error> {
    let words: Vec<_> = std::env::args_os().skip(1).collect();
    let [file, longest, output] = [0, 1, 2].map(|place| PathBuf::from(&words[place]));
    let kind = Kind::of(&file)?.ok_or(converter::error::Error::Unknown)?;
    let longest = longest.to_string_lossy().parse().expect("a number of dots");
    let Sight { measures, picture } = look(&file, kind, longest)?;
    // Opens the file once more, so not while the time is taken.
    if words.get(3).is_none_or(|word| word != "--timed") {
        assert_eq!(measures, measure(&file, kind)?);
    }
    println!("{measures:?}");
    match picture {
        Some(picture) => std::fs::write(output, picture)?,
        None => println!("no picture"),
    }
    Ok(())
}
