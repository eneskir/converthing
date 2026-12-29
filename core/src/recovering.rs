//! `recover`: the original again, of a result and the small file beside it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use converter::recovery;

/// Gives an original back, byte by byte, from a recovery file and the result that it was made with.
#[derive(Parser)]
#[command(name = "converter recover")]
struct Options {
    /// The recovery file
    file: PathBuf,
    /// The folder for the original; without it that is the one of the recovery file
    output: Option<PathBuf>,
    /// The result that it belongs to, if that is not beside it
    #[arg(long, value_name = "FILE")]
    with: Option<PathBuf>,
}

/// Does the work if the first word asks for it.
pub fn asked(words: &[OsString]) -> Option<ExitCode> {
    if words.get(1)? != "recover" {
        return None;
    }
    let Options { file, output, with } = Options::parse_from(words.get(1..)?);
    let folder = output.as_deref().or(file.parent()).unwrap_or(Path::new("."));
    let restored = recovery::names(&file).and_then(|(original, _)| {
        let output = folder.join(original);
        recovery::restore(&file, with.as_deref(), &output).map(|()| output)
    });
    Some(match restored {
        Ok(original) => {
            println!("{}: the original is there again, byte by byte: {}", file.display(), original.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}: not recovered, {error}", file.display());
            ExitCode::FAILURE
        }
    })
}
